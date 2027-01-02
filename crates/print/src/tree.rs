//! Build an F# implementation file and pass it to [`crate::print_impl_file`].
//!
//! Start with [`ImplFile`]. Choose a file with no header, a named module,
//! or a sequence of namespace sections. Use [`ModuleDecls`] to collect
//! declarations and check for conflicting names.
//!
//! Choose the target F# [version](crate::version) when you build the tree.
//! For example, `ImplFile<V8_0>` lets you use `_.Length`, which requires
//! F# 8. See [`Version`] for the features the tree checks.
//!
//! The tree stores syntax. The printer chooses line breaks and parentheses
//! to preserve the grouping. The tree omits comments and original layout.

use std::collections::{HashMap, HashSet};
use std::fmt::Debug;
use std::hash::Hash;
use std::marker::PhantomData;

use crate::doc::DocComment;
use crate::names::{
    EntityName, EntityPath, EntityRef, ExceptionName, Ident, InfixOperator, LongIdent, Operator,
    PrefixOperator, TyparName, UnionCaseName, ValueName, ValueRef, VarName,
};
use crate::vec::{Vec1, Vec2};
use crate::version::{Available, Gate, LanguageFeature, Unavailable, Version};

/// An implementation file (`.fs`).
///
/// Most files don't need [`Self::nowarn`]. For those, convert the
/// [`FileContents`] with `into()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplFile<V: Version> {
    pub nowarn: NoWarn,
    pub contents: FileContents<V>,
}

impl<V: Version> From<FileContents<V>> for ImplFile<V> {
    /// A file that doesn't turn any warning off.
    fn from(contents: FileContents<V>) -> Self {
        ImplFile {
            nowarn: NoWarn::none(),
            contents,
        }
    }
}

/// The warnings that are turned off in a whole file.
///
/// Suppose that a file refers to a type that is marked as `Obsolete`. F# reports
/// warning 44 there, which fails a build that treats warnings as errors. Turn it off
/// with `#nowarn "44"`:
///
/// ```
/// use borzoi_print::print_impl_file;
/// use borzoi_print::tree::{
///     Const, Expr, FileContents, ImplFile, ModuleDecl, ModuleDecls, NoWarn, WarningNumber,
/// };
/// use borzoi_print::version::V7_0;
///
/// let unit = ModuleDecl::Expr(Expr::Const(Const::Unit));
/// let declarations = ModuleDecls::new(vec![unit]).unwrap();
/// let file = ImplFile::<V7_0> {
///     nowarn: NoWarn::new(vec![WarningNumber::new(44).unwrap()]).unwrap(),
///     contents: FileContents::AnonModule(declarations),
/// };
/// assert_eq!(print_impl_file(&file), "#nowarn \"44\"\n()\n");
/// ```
///
/// F# also has ways to turn a warning off in part of a file. The tree doesn't
/// support them, as they don't mean the same in every version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoWarn(Vec<WarningNumber>);

impl NoWarn {
    /// # Errors
    ///
    /// Returns [`DeclRefusal::DuplicateWarning`] if a number occurs twice. F# 10
    /// reports that (FS3876).
    pub fn new(numbers: Vec<WarningNumber>) -> Result<Self, DeclRefusal> {
        match first_duplicate(numbers.iter()) {
            Some(number) => Err(DeclRefusal::DuplicateWarning(*number)),
            None => Ok(NoWarn(numbers)),
        }
    }

    pub fn none() -> Self {
        NoWarn(Vec::new())
    }

    pub fn numbers(&self) -> &[WarningNumber] {
        &self.0
    }
}

/// The number of a warning, such as 44 for FS0044.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WarningNumber(u32);

impl WarningNumber {
    /// Returns `None` if the number is greater than `i32::MAX`. F# rejects those
    /// (FS0203).
    pub fn new(number: u32) -> Option<Self> {
        i32::try_from(number).ok().map(|_| WarningNumber(number))
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

/// What an [`ImplFile`] declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileContents<V: Version> {
    /// A file with no `module` or `namespace` header.
    AnonModule(ModuleDecls<V>),
    /// `module A.B` followed by its declarations.
    NamedModule(NamedModule<V>),
    /// One or more `namespace` sections.
    Namespaces(Sections<V>),
}

/// A `module A.B` header and the declarations that follow it in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedModule<V: Version> {
    pub doc: Option<DocComment>,
    pub attributes: Vec<Attribute<V>>,
    pub access: Option<Access>,
    pub name: EntityPath,
    pub body: ModuleBody<V>,
}

/// A namespace header and its declarations.
///
/// To define a value in a namespace, put its `let` binding inside a
/// [`NestedModule`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Namespace<V: Version> {
    name: NamespaceName,
    body: ModuleBody<V>,
}

impl<V: Version> Namespace<V> {
    /// Creates one namespace section.
    ///
    /// # Errors
    ///
    /// Returns [`DeclRefusal::ValueInNamespace`] if the body contains a
    /// top-level `let` or an expression other than `()` or `do ()` (FS0201).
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

/// The namespace that a section contributes declarations to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamespaceName {
    /// `namespace global`
    Global,
    /// `namespace A.B`
    Named(EntityPath),
}

/// The namespace sections of one file, in source order.
///
/// You can split a namespace across several sections. For example, two
/// `namespace Acme` sections can each declare a different type. They
/// cannot both define a type called `Order` with no type parameters.
///
/// A namespace can also conflict with a declaration. For example,
/// `namespace Acme.Orders` introduces `Orders` inside `Acme`, even if that
/// section is empty. A separate `namespace Acme` section can't then
/// define a type called `Orders` with no type parameters.
///
/// A `namespace global` section adds declarations at the file's root.
/// Its names are checked against earlier global declarations and the
/// first component of each earlier namespace path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sections<V: Version>(Vec1<Namespace<V>>);

impl<V: Version> Sections<V> {
    /// Checks for name conflicts between sections in the order given.
    /// Use [`Self::one`] if you have just one section.
    ///
    /// # Errors
    ///
    /// Returns [`DeclRefusal::SectionsClash`] for a conflict or
    /// [`DeclRefusal::SectionsMayClash`] if the result depends on how
    /// the compiler resolves an attribute.
    pub fn new(sections: Vec1<Namespace<V>>) -> Result<Self, DeclRefusal> {
        let mut file = FileScope::new();
        let no_names = HashSet::new();
        for section in sections.as_slice() {
            let decls = section.body.decls();
            let mut entities = Vec::new();
            for d in decls {
                entities.extend(d.claims()?.1);
            }
            // A type named X with no type parameters makes F# compile
            // a module named X as XModule only in this same section.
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

    /// Creates a file's list of sections from a single namespace.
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
    pub name: EntityRef,
    pub args: ConstructorArgs<V>,
}

/// Arguments to a constructor in an attribute or a `new` expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConstructorArgs<V: Version> {
    /// Pass one value. For example, `new T ((x, y))` passes one tuple and
    /// `new T (())` passes the unit value.
    Value(Expr<V>),
    /// Pass an argument list, as in `new T (x, y, Width = 5)`. A named
    /// argument can set a property. Use [`Args::Empty`] for `new T ()`
    /// or an attribute without arguments. F# treats `[<A>]` and `[<A()>]`
    /// alike.
    List(Args<V>),
}

/// The arguments to a call such as `M(a, b, width = 5)`.
///
/// Use [`Expr::MethodApp`] with [`Args::Positional`] to pass `a` and `b`
/// as two separate arguments. To pass just one value, use [`Expr::App`].
/// For example, `M((a, b))` passes a single tuple.
///
/// Use [`Args::Named`] for `M(width = 5)`. To pass the result of an
/// equality test, use a positional expression as in `M((width = 5))`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Args<V: Version> {
    /// Call a method with no arguments, as in `M()`. Passing unit, as in
    /// `M(())`, can select another overload or fail with FS0501.
    Empty,
    /// Two or more positional arguments, as in `M(a, b)`.
    Positional(Vec2<Expr<V>>),
    /// One or more named arguments. Any positional arguments come first,
    /// as in `M(a, width = 5)`.
    Named {
        positional: Vec<Expr<V>>,
        named: NamedArgs<V>,
    },
}

/// One or more named arguments with distinct names.
///
/// For example, `M(x = 1, x = 2)` repeats `x`. If you intend to pass two
/// comparisons to a function, use [`Args::Positional`] instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedArgs<V: Version>(Vec1<NamedArg<V>>);

impl<V: Version> NamedArgs<V> {
    /// Checks that each name occurs only once (FS0364). Returns the
    /// original arguments on failure. The arguments `x = 1` and `?x = None`
    /// both count as uses of `x`.
    pub fn new(args: Vec1<NamedArg<V>>) -> Result<Self, Vec1<NamedArg<V>>> {
        if first_duplicate(args.as_slice().iter().map(|arg| &arg.name)).is_some() {
            return Err(args);
        }
        Ok(NamedArgs(args))
    }

    /// Creates a list containing just `name = value`.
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
    /// Set this to `true` to pass an option, as in `?x = Some 1` or
    /// `?x = None`. Use `false` for `x = 1`. F# permits the `?x` form for
    /// optional parameters of methods and constructors. Keep this `false`
    /// for attributes and ordinary function calls.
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
    /// `open A.B` or `open global.A.B`
    Open(EntityRef),
    /// `module M = …`
    NestedModule(NestedModule<V>),
    /// `module M = A.B`
    ModuleAbbrev { name: Ident, target: EntityRef },
    /// `type A = … and B = …`
    Types(Vec1<TypeDefn<V>>),
    /// `type T with …`
    Extension(TypeExtension<V>),
    /// `exception E of …`
    Exception(ExceptionDefn),
}

impl<V: Version> ModuleDecl<V> {
    /// Returns `true` if [`Namespace::new`] would reject this declaration
    /// directly inside a namespace (FS0201). This applies to `let` bindings
    /// and all expressions except `()` and `do ()`.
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
    pub doc: Option<DocComment>,
    pub attributes: Vec<Attribute<V>>,
    pub access: Option<Access>,
    pub name: EntityName,
    pub body: ModuleBody<V>,
}

/// The declarations in a module or namespace. Use [`Self::Rec`] for
/// `module rec` or `namespace rec`.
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

/// Declarations in one module or namespace, in source order.
///
/// Use [`Self::new`] when you have all the declarations, or start with
/// `ModuleDecls::default()` and call [`Self::push`] to add them one at a time.
///
/// # Conflicting names
///
/// Both methods check for duplicate definitions (FS0037). They compare
/// values with other values. They also compare types, exceptions and modules
/// with each other. A type's name includes its number of type parameters, so `Box`
/// and `Box<'T>` can coexist. Module abbreviations and union cases don't
/// reserve names in these checks.
///
/// A conflict can involve a name that only appears in the compiled code.
/// For example, a module that defines `let size = 3` may already have a
/// getter called `get_size`. Adding `let get_size () = 3` can then fail.
/// Likewise, if the module `Box` sits beside a non-generic type `Box`, F#
/// compiles the module as `BoxModule`. That name can conflict with another
/// declaration.
///
/// Both methods reject even a possible conflict. For example, an attribute
/// that takes a string might be an alias for `CompiledName`. Even on
/// `let _ = …`, that string could become the name of a value if the
/// enclosing module is recursive. See [`DeclRefusal`] for how to tell
/// which name was involved.
///
/// The same checks apply to recursive groups, even when F# would accept
/// a particular combination, such as a module and an exception of the
/// same name in a `module rec`.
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
    /// Checks the declarations together, preserving their order. A type
    /// can affect the compiled name of a module even if the type appears
    /// later in the list.
    ///
    /// # Errors
    ///
    /// Returns a [`DeclRefusal`] if names conflict, might conflict or
    /// can't be determined from the declarations.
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

    /// Appends `decl` if its names are compatible with the list so far.
    /// Use [`Self::new`] if a later type declaration will resolve a name
    /// conflict by giving a module the `Module` suffix.
    ///
    /// # Errors
    ///
    /// On failure the list stays unchanged. You get back the reason and
    /// the declaration you tried to add.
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

/// Whether a declaration definitely uses a name or only might use it.
/// `May` sorts first so `min` gives the weaker of two claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Sure {
    May,
    Certain,
}

/// The source name of a value and the additional names F# may generate
/// for it. A wildcard binding can have a compiled name without having
/// a source name.
#[derive(Debug, Clone)]
struct ValueClaims {
    name: Option<ValueName>,
    binds: Sure,
    derived: Vec<(String, Sure)>,
}

/// A type, exception or module that contributes names to the current scope.
#[derive(Debug, Clone)]
enum EntityClaims {
    /// A type's logical name (for example, ``X`2`` for `X<'T, 'U>`), whether
    /// it has no type parameters, and any possible compiled names.
    Type {
        logical: String,
        plain: bool,
        renamed: Vec<String>,
    },
    /// An exception `X` can conflict with an earlier `X` or `XException`.
    Exception(String),
    /// An attribute can make F# append `Module` to the module name.
    Module { name: String, maybe_suffixed: bool },
}

/// Names reserved by earlier declarations, indexed so that adding a
/// declaration requires checking only the names it affects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Claims {
    /// Value identifiers other than operators. We reject identifiers
    /// starting with `op_` before recording any names.
    idents: HashMap<String, Sure>,
    operators: HashMap<Operator, Sure>,
    /// A derived name starting with `op_` could conflict with an operator.
    op_prefixed: bool,
    /// Additional names that values can reserve, such as `get_x`.
    derived: HashMap<String, Sure>,
    /// Names reserved by types and exceptions.
    entity_names: HashMap<String, Sure>,
    /// Maps a module name to whether an attribute might add the `Module` suffix.
    modules: HashMap<String, bool>,
    /// Names of non-generic types. A module with one of these names gets a suffix.
    type_names: HashSet<String>,
}

/// Keeps the strongest claim to a name.
fn record_claim<K: Eq + Hash>(map: &mut HashMap<K, Sure>, key: K, sure: Sure) {
    let slot = map.entry(key).or_insert(sure);
    *slot = (*slot).max(sure);
}

/// Non-generic type names from earlier declarations and the declaration
/// currently being checked.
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

/// The possible compiled names of a module in this list.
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
    /// Does `v` conflict with an earlier value? A definite conflict takes
    /// precedence over a possible one.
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
            Some(ValueName::Ident(i)) => {
                record_claim(&mut self.idents, i.as_str().to_owned(), v.binds)
            }
            Some(ValueName::Operator(o)) => record_claim(&mut self.operators, o.clone(), v.binds),
            None => {}
        }
        for (n, sure) in &v.derived {
            record_claim(&mut self.derived, n.clone(), (*sure).min(v.binds));
            self.op_prefixed |= n.starts_with("op_");
        }
    }

    /// Checks whether any module other than `except` uses `name`, either
    /// directly or after adding the `Module` suffix.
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

    /// Checks for a conflict with an earlier type, exception or module.
    /// Pass `except` to skip a module whose name is being rechecked.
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

    /// The names F# compares across sections of a named namespace. These
    /// include the `Module` suffix but exclude a type's `CompiledName` and
    /// an exception's `Exception` suffix.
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

    /// The names to check within a declaration list. These include possible
    /// compiled names of types and exceptions.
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
                record_claim(&mut self.entity_names, logical.clone(), Sure::Certain);
                for n in renamed {
                    record_claim(&mut self.entity_names, n.clone(), Sure::May);
                }
                if *plain {
                    self.type_names.insert(logical.clone());
                }
            }
            // An exception checks its compiled name against the entities
            // before it, but F# keys it by its name alone for the ones after.
            EntityClaims::Exception(name) => {
                record_claim(&mut self.entity_names, name.clone(), Sure::Certain);
            }
            EntityClaims::Module {
                name,
                maybe_suffixed,
            } => {
                self.modules.insert(name.clone(), *maybe_suffixed);
            }
        }
    }

    /// Records all the names of a declaration if none conflict. On failure,
    /// returns the reason and leaves the list of names unchanged.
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
        // A single declaration can bind several values. Check for
        // conflicts within it as well as with earlier declarations.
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
        // Adding a non-generic type X can change the compiled name of an
        // earlier module X. Check XModule against all the other declarations.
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

/// Declarations in one namespace across the sections processed so far.
#[derive(Debug, Default)]
struct NamespaceScope {
    /// The logical names of types, exceptions and modules in this namespace.
    entities: HashMap<String, Sure>,
    /// Maps nested namespace names to indices in [`FileScope::namespaces`].
    namespaces: HashMap<String, usize>,
}

/// Names introduced by the namespace sections processed so far.
#[derive(Debug)]
struct FileScope {
    /// Every namespace in the file, starting at the root. Indexing into a
    /// flat list keeps stack usage independent of namespace depth, even
    /// when dropping the scope.
    namespaces: Vec<NamespaceScope>,
    /// Possible compiled names of types declared in `namespace global`.
    /// Later global sections check these too.
    renamed: HashSet<String>,
}

/// The strongest conflict found so far and the name involved.
type Clash = Option<(Sure, String)>;

/// Records the first conflict. A definite conflict replaces a possible one.
fn note_clash(worst: &mut Clash, sure: Option<Sure>, name: &str) {
    if let Some(s) = sure
        && worst.as_ref().is_none_or(|(w, _)| s > *w)
    {
        *worst = Some((s, name.to_owned()));
    }
}

impl FileScope {
    /// Index of the global namespace.
    const ROOT: usize = 0;

    /// Starts with an empty global namespace.
    fn new() -> Self {
        FileScope {
            namespaces: vec![NamespaceScope::default()],
            renamed: HashSet::new(),
        }
    }

    /// Checks a section against the preceding sections and adds its
    /// declarations to the file. On error, discard the scope because
    /// some of the new names may already have been recorded.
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
                    // The global namespace uses the same checks as one list
                    // of declarations. Compare compiled names too, including
                    // those supplied by earlier types' attributes.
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
                // Named sections only compare logical names.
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
        // ModuleDecls has already checked for conflicts within this
        // section, so only earlier sections count in the checks above.
        for e in entities {
            for (name, sure) in logical(e) {
                record_claim(&mut self.namespaces[scope].entities, name, sure);
            }
        }
        match worst {
            None => Ok(()),
            Some((Sure::Certain, name)) => Err(DeclRefusal::SectionsClash(name)),
            Some((Sure::May, name)) => Err(DeclRefusal::SectionsMayClash(name)),
        }
    }
}

/// Returns arguments that might specify a compiled name or a module suffix.
fn renaming_args<V: Version>(a: &Attribute<V>) -> Vec<&Expr<V>> {
    // CompiledName and CompilationRepresentation each take one constructor
    // argument. Their properties are read-only, so neither accepts a
    // positional argument followed by property assignments. A named
    // argument has to match the constructor parameter exactly.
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

/// Could an attribute on this binding specify a compiled name?
fn may_be_compiled_name<V: Version>(attributes: &[Attribute<V>]) -> bool {
    // An alias can hide CompiledName behind any attribute name. With no
    // name resolution we have to err on the side of rejecting a binding.
    // This includes a string passed as `flags` or extra named arguments
    // alongside `compiledName` (#1553).
    possible_compiled_names(attributes).map_or(true, |names| !names.is_empty())
}

/// Collects strings that could be compiled names. A non-constant argument
/// could evaluate to any name, so return the offending attribute instead.
fn possible_compiled_names<V: Version>(
    attributes: &[Attribute<V>],
) -> Result<Vec<String>, DeclRefusal> {
    let mut out = Vec::new();
    for a in attributes {
        for arg in renaming_args(a) {
            match arg {
                Expr::Const(Const::String(s)) => out.push(s.clone()),
                Expr::Const(_) => {}
                _ => {
                    let path = a.name.path().segments().iter().map(Ident::as_str);
                    let name = match a.name {
                        EntityRef::Plain(_) => path.collect::<Vec<_>>(),
                        EntityRef::Global(_) => std::iter::once("global").chain(path).collect(),
                    };
                    return Err(DeclRefusal::UnreadableName(name.join(".")));
                }
            }
        }
    }
    Ok(out)
}

/// How F# may quote a value's name when forming `get_x` and `set_x`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// F# adds double backticks. Since identifiers in the tree can't
    /// contain backticks, no explicit name can match a generated accessor.
    Quoted,
    /// The compiler may quote a name even when the printer writes it
    /// without quotes. Its keyword list and identifier rules differ.
    PlainOrQuoted,
}

/// Determines whether F# must quote this identifier. Returns an error if
/// F# might interpret it as an operator name or an active pattern.
fn identifier_spelling(name: &Ident) -> Result<Spelling, DeclRefusal> {
    let s = name.as_str();
    let quoted = |c: char| c.is_ascii() && !(c.is_ascii_alphanumeric() || c == '_' || c == '\'');
    let display = s
        .strip_prefix("get_")
        .or_else(|| s.strip_prefix("set_"))
        .unwrap_or(s);
    // F# can turn op_Addition into (+). It can also interpret a name in
    // parentheses as an operator, an active pattern, or the part of a
    // getter or setter name after get_ or set_. We can't reliably predict
    // the resulting display name.
    let parenthesised = display.starts_with('(') && display.ends_with(')');
    if s.starts_with("op_") || parenthesised {
        Err(DeclRefusal::UnmodelledName(name.clone()))
    } else if s.chars().any(quoted) {
        Ok(Spelling::Quoted)
    } else {
        Ok(Spelling::PlainOrQuoted)
    }
}

/// Returns the quoting rules for an identifier, or `None` for an operator.
fn value_spelling(name: &ValueName) -> Result<Option<Spelling>, DeclRefusal> {
    match name {
        ValueName::Ident(i) => identifier_spelling(i).map(Some),
        ValueName::Operator(_) => Ok(None),
    }
}

impl<V: Version> ModuleDecl<V> {
    /// Returns the names of non-generic types in this declaration.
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

    /// Lists the names this declaration reserves for values and for entities.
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
                        renamed: possible_compiled_names(&t.attributes)?,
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
    /// Adds the possible names of the values introduced by this binding.
    fn claims(&self, out: &mut Vec<ValueClaims>) -> Result<(), DeclRefusal> {
        let attributes = possible_compiled_names(&self.attributes)?;
        let renamed = || attributes.iter().map(|n| (n.clone(), Sure::May));
        match &self.head {
            BindingHead::Name {
                is_mutable, name, ..
            } => {
                let mut derived: Vec<(String, Sure)> = renamed().collect();
                // F# may generate a getter and, for mutable values, a setter.
                // It omits these when it infers a function or generic value.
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
                // A recursive `_` binding creates a value that an attribute
                // can rename. An enclosing module could make this recursive
                // even without `let rec`, so we may also reject a harmless
                // attribute on a non-recursive binding (#1658).
                if matches!(p.pat(), Pat::Wildcard) && !attributes.is_empty() {
                    out.push(ValueClaims {
                        name: None,
                        binds: Sure::May,
                        derived: renamed().collect(),
                    });
                }
                // A pattern name could refer to a union case, exception or
                // literal in scope. Treat each binding as a possibility.
                let mut names: Vec<Ident> = Vec::new();
                p.pat().names(&mut names);
                let mut seen = HashSet::new();
                for n in names.into_iter().filter(|n| seen.insert(n.clone())) {
                    let getter = match identifier_spelling(&n)? {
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

/// Checks for repeated names. An identifier starting with `op_` might be
/// the compiled name of any operator in the group.
fn has_conflicting_names<'a>(names: impl IntoIterator<Item = &'a ValueName>) -> bool {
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

/// The body of a `module rec` or `namespace rec` declaration.
///
/// Put `open` declarations first (FS3200), followed by module abbreviations
/// such as `module M = A.B` (FS3201), then the remaining declarations.
/// Each `let` binding is implicitly recursive, so it cannot be mutable
/// (FS0874) and the only pattern allowed is `_` (FS3521). You can still
/// bind values and functions by name.
///
/// The same rules apply inside every nested module, even one written
/// without `rec`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecDecls<V: Version>(ModuleDecls<V>);

impl<V: Version> RecDecls<V> {
    /// Checks that the declarations can form a recursive group. Returns
    /// the original list if it breaks any of the rules for [`RecDecls`].
    pub fn new(decls: ModuleDecls<V>) -> Result<Self, ModuleDecls<V>> {
        if valid_in_recursive_module(decls.decls()) {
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

/// Checks the rules for a recursive group, including its nested modules.
fn valid_in_recursive_module<V: Version>(decls: &[ModuleDecl<V>]) -> bool {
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
                ModuleBody::NonRec(inner) => valid_in_recursive_module(inner.decls()),
                ModuleBody::Rec(_) => true,
            },
            _ => true,
        })
}

/// A single `let` binding or a group introduced by `let rec`.
///
/// Use [`ModuleBindings::new`] to check the group for use at module level
/// or [`LocalBindings::new`] for use inside an expression.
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

    /// Checks the restrictions shared by module bindings and local bindings.
    fn satisfies_common_rules(&self) -> bool {
        let is_rec = matches!(self, LetBindings::Rec(_));
        let names = self.as_slice().iter().filter_map(|b| match &b.head {
            BindingHead::Name { name, .. } | BindingHead::Function { name, .. } => Some(name),
            BindingHead::Pattern(_) => None,
        });
        !has_conflicting_names(names)
            && self.as_slice().iter().all(|b| match &b.head {
                BindingHead::Name { is_mutable, .. } => !b.is_inline && !(*is_mutable && is_rec),
                BindingHead::Function { .. } => true,
                BindingHead::Pattern(p) => {
                    !b.is_inline && !(is_rec && !matches!(p.pat(), Pat::Wildcard))
                }
            })
    }
}

/// A group of `let` bindings that can appear at module level.
///
/// Only functions can be `inline` (FS0832, FS0829). In a `let rec` group
/// the names must be distinct (FS0037), a binding cannot be mutable
/// (FS0874), and the only pattern allowed is `_` (FS3521). For example,
/// `let (x, y) = pair` is valid, but `let rec (x, y) = pair` is rejected.
///
/// [`RecDecls::new`] checks the additional restrictions that apply when
/// the enclosing module is recursive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleBindings<V: Version>(LetBindings<V>);

impl<V: Version> ModuleBindings<V> {
    /// Checks the rules for [`ModuleBindings`]. Returns the original
    /// bindings if a check fails, including when the group contains both
    /// an operator and a name starting with `op_` that could be its
    /// compiled name.
    pub fn new(bindings: LetBindings<V>) -> Result<Self, Box<LetBindings<V>>> {
        if bindings.satisfies_common_rules() {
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

/// A group of `let` bindings inside an expression or computation expression.
///
/// Local bindings must satisfy the rules for [`ModuleBindings`]. They also
/// cannot have access modifiers such as `private` (FS0646) or attributes
/// (FS0824).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalBindings<V: Version>(LetBindings<V>);

impl<V: Version> LocalBindings<V> {
    /// Checks that the group can be used inside an expression. Returns
    /// the original bindings if a check fails.
    pub fn new(bindings: LetBindings<V>) -> Result<Self, Box<LetBindings<V>>> {
        let local = |b: &Binding<V>| {
            let access = match &b.head {
                BindingHead::Name { access, .. } | BindingHead::Function { access, .. } => *access,
                BindingHead::Pattern(_) => None,
            };
            b.attributes.is_empty() && access.is_none()
        };
        if bindings.satisfies_common_rules() && bindings.as_slice().iter().all(local) {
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

/// One binding in a [`LetBindings`] group.
///
/// For example, in `let inline twice x = x + x`, the head is a
/// [`BindingHead::Function`] named `twice` with one parameter, `is_inline`
/// is `true`, and the body is the expression `x + x`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding<V: Version> {
    doc: Option<DocComment>,
    attributes: Vec<Attribute<V>>,
    is_inline: bool,
    head: BindingHead<V>,
    body: Expr<V>,
}

impl<V: Version> Binding<V> {
    /// Builds a binding and checks whether an attribute might give several
    /// values the same compiled name.
    ///
    /// # Errors
    ///
    /// Returns [`DeclRefusal::RenamesSeveralValues`] and all four inputs
    /// if a pattern could bind several values and an attribute could be
    /// `CompiledName` (FS0755). For example, `let (x, y) = pair` binds two
    /// values, so it cannot have a single compiled name.
    ///
    /// The check applies to every target version, including versions before
    /// F# 8. It can reject code the compiler accepts. For example, a custom
    /// attribute that takes a string might be an alias for `CompiledName`.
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
        // Apply FS0755 even for target versions below F# 8. Some older
        // compilers predate the rule, but it is independent of the language
        // version selected in a compiler that enforces it (#1554).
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
            doc: None,
            attributes,
            is_inline,
            head,
            body,
        })
    }

    /// Replaces the documentation, which is `None` for a new binding.
    pub fn with_doc(mut self, doc: Option<DocComment>) -> Self {
        self.doc = doc;
        self
    }

    pub fn doc(&self) -> Option<&DocComment> {
        self.doc.as_ref()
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

/// The name, function parameters or pattern on the left of a `let` binding.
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
    /// Use a pattern to destructure a value. For example, `let (Some x) = v`
    /// extracts `x` from `v`. Without the parentheses, `let Some x = v`
    /// defines a function named `Some`. The wildcard `_` can also appear
    /// in a recursive group as `let rec _ = …`.
    Pattern(LinearPat<V>),
}

/// A type definition, either on its own or in a `type … and …` group.
///
/// For example, in `type Pair<'T> = { Left: 'T; Right: 'T }` the name is
/// `Pair`, the only type parameter is `'T`, and the representation is a
/// [`TypeRepr::Record`] with two fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeDefn<V: Version> {
    doc: Option<DocComment>,
    attributes: Vec<Attribute<V>>,
    access: Option<Access>,
    name: EntityName,
    typars: Vec<TyparName>,
    repr: TypeRepr<V>,
}

/// Why a constructor rejected a declaration or a group of declarations.
///
/// Some conflicts depend on information only the F# compiler can resolve.
/// For example, [`Self::DuplicateValue`] means two bindings use the same
/// name. [`Self::MayDuplicateValue`] means the names could conflict once
/// F# resolves a pattern or chooses a compiled name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclRefusal {
    /// A file turns off a warning twice (FS3876).
    DuplicateWarning(WarningNumber),
    /// A type parameter is declared twice (FS0037).
    DuplicateTypar(TyparName),
    /// An abbreviation does not use this type parameter (FS0035).
    UnusedTypar(TyparName),
    /// Two fields in the same record, union case or exception have this name.
    DuplicateField(Ident),
    /// A union case is declared twice (FS0037).
    DuplicateCase(Ident),
    /// A type implements an interface twice (FS0888).
    DuplicateInterface(NamedType),
    /// The target version predates F# 5, so a type can't implement both
    /// `I<int>` and `I<string>`, for example (FS3350).
    InterfaceAtTwoTypes(EntityRef),
    /// Two parameters of an abstract slot have this name (FS3550).
    DuplicateParameter(Ident),
    /// A curried abstract member has an optional parameter (FS0440).
    OptionalInCurried(Ident),
    /// The union case name `Tags` conflicts with the type F# generates
    /// for case tags (FS1219).
    CaseNamedTags,
    /// A type contains `_` where F# requires an explicit type (FS0715).
    AnonymousType,
    /// A namespace contains a `let` binding or an expression other than
    /// `()` or `do ()` at the top level (FS0201).
    ValueInNamespace,
    /// A type parameter is used without being declared (FS0039).
    /// Exception declarations cannot introduce type parameters.
    UndeclaredTypar(TyparName),
    /// Two union cases generate the same test property in F# 9 or later
    /// (FS0438). For example, `[]` and `Empty` both generate `IsEmpty`.
    DuplicateTester(String),
    /// A case name conflicts with a test property in F# 9 or later
    /// (FS0023). For example, the case `A` generates a property `IsA`,
    /// so another case cannot be called `IsA`.
    CaseNamedAsTester(Ident),
    /// An explicit field name conflicts with one F# generates for an
    /// unnamed field (FS3176). Examples include `Item` and `Item1` in a
    /// union case, and `Data0` in an exception.
    FieldNamedAsGenerated(Ident),
    /// This value conflicts with another value in the same declaration
    /// or an earlier declaration in the list (FS0037).
    DuplicateValue(ValueName),
    /// This value could conflict with another value. For example, a
    /// name in a pattern might bind a new value or refer to an existing
    /// union case. See [`ModuleDecls`].
    MayDuplicateValue(ValueName),
    /// An attribute on `let _ = …` might assign the same compiled name
    /// as another value in the list. A recursive wildcard binding creates
    /// a value even though the source gives it no name (FS0037).
    WildcardMayClaimValue,
    /// Two types, exceptions or modules in one list use this name (FS0037).
    DuplicateEntity(String),
    /// Two types, exceptions or modules could share this name, depending
    /// on how F# resolves their attributes.
    MayDuplicateEntity(String),
    /// An attribute on a value or type could set its compiled name, but
    /// the argument isn't a constant. The string identifies the attribute.
    UnreadableName(String),
    /// F# may treat this identifier as an operator or a related name,
    /// so the constructor can't determine the names to check. Examples
    /// include `op_Addition`, `(+)` and `get_(+)`.
    UnmodelledName(Ident),
    /// An attribute on a pattern might give several values the same
    /// compiled name (FS0755). See [`Binding::new`].
    RenamesSeveralValues,
    /// Two [namespace sections](Sections) introduce conflicting names
    /// (FS0247–FS0250, FS3889 or FS0037). For example, a type and a
    /// nested namespace have the same name.
    SectionsClash(String),
    /// Two [namespace sections](Sections) may introduce conflicting names,
    /// depending on how F# resolves an attribute.
    SectionsMayClash(String),
}

impl<V: Version> TypeDefn<V> {
    /// Builds a type from its name, type parameters and representation.
    ///
    /// # Errors
    ///
    /// Returns a [`DeclRefusal`] if a type parameter is repeated or missing,
    /// or if an abbreviation leaves a parameter unused. The constructor
    /// also checks for `_` in types, duplicate fields or cases, and
    /// conflicting interface implementations.
    ///
    /// Before F# 5, a type can't implement the same generic interface with
    /// different arguments. From F# 9, union case names must also avoid
    /// conflicts with generated properties such as `IsSome` for `Some`.
    ///
    /// The constructor compares interfaces as written. Only the compiler
    /// can tell whether `I` and `M.I` refer to the same interface or whether
    /// two methods have conflicting signatures.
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
            // Exact duplicates have already failed. A repeated name and
            // arity here means that the type arguments differ.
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
            doc: None,
            attributes,
            access,
            name,
            typars,
            repr,
        })
    }

    /// Replaces the documentation, which is `None` for a new type.
    pub fn with_doc(mut self, doc: Option<DocComment>) -> Self {
        self.doc = doc;
        self
    }

    pub fn doc(&self) -> Option<&DocComment> {
        self.doc.as_ref()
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

/// Returns the first item equal to an earlier one.
fn first_duplicate<'a, T: Eq + Hash + 'a>(items: impl Iterator<Item = &'a T>) -> Option<&'a T> {
    let mut seen: HashSet<&T> = HashSet::new();
    items.into_iter().find(|item| !seen.insert(item))
}

/// The part of an F# type definition after the `=`.
///
/// Use [`TypeDefn::new`] to give the type a name and declare its type parameters.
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
    /// A type that declares only abstract members, such as
    /// `type IShape = abstract Area : float`. F# treats it as an interface
    /// unless you add the `AbstractClass` attribute to the type definition.
    Slots(Vec1<AbstractSlot<V>>),
}

impl<V: Version> TypeRepr<V> {
    /// Returns the members and interface implementations of a record or
    /// union in declaration order. Returns an empty slice for an abbreviation
    /// or a type that declares only abstract members.
    pub fn members(&self) -> &[TypeMember<V>] {
        match self {
            TypeRepr::Abbrev(_) | TypeRepr::Slots(_) => &[],
            TypeRepr::Record { members, .. } | TypeRepr::Union { members, .. } => members,
        }
    }

    /// Lists the interfaces this type implements, in declaration order.
    fn interfaces(&self) -> impl Iterator<Item = &NamedType> {
        self.members().iter().filter_map(|m| match m {
            TypeMember::Interface(i) => Some(&i.interface),
            TypeMember::Member(_) => None,
        })
    }

    /// Lists the type parameters the enclosing type must declare.
    fn typars(&self) -> Vec<TyparName> {
        // A method can introduce a type parameter of its own, even in an
        // abstract signature. F# reports undeclared parameters in abstract
        // properties when it checks the property.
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

/// A declaration that follows the fields of a record or the cases of a union.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeMember<V: Version> {
    /// A member you can access directly on the type or one of its instances.
    Member(Member<V>),
    /// `interface I with …`
    Interface(InterfaceImpl<V>),
}

/// An explicit implementation of one interface.
///
/// Use [`TypeMember::Interface`] for an implementation on a record or union,
/// such as `interface IDisposable with …`. Use [`Expr::Object`] for an
/// object expression such as `{ new IDisposable with … }`. In either case,
/// callers access these members through the interface.
///
/// You can implement instance members only. F# checks the signatures
/// against the interface when it compiles the implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceImpl<V: Version> {
    pub interface: NamedType,
    /// Leave this empty for an interface that requires no implementations.
    /// The printer then omits `with`, producing `interface I` or `{ new I }`.
    /// On a type, F# skips the check for missing members when `with` is absent.
    pub members: Vec<InstanceMember<V>>,
}

/// A type name with optional type arguments, such as `IDisposable` or
/// `IComparable<int>`. Use this to name an interface or call a constructor.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NamedType {
    pub name: EntityRef,
    pub args: Vec<Type>,
}

/// Adds members to an existing type, as in `type A.T<'a, 'b> with …`.
///
/// If the extension and type definition are in the same file and the same
/// namespace or module, F# compiles the members as part of the type. To
/// extend a type defined elsewhere, put the extension in a module. F#
/// compiles those members as functions in that module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeExtension<V: Version> {
    name: EntityRef,
    typars: Vec<TyparName>,
    members: Vec1<Member<V>>,
}

impl<V: Version> TypeExtension<V> {
    /// Extends `name` with at least one member. Give each type parameter
    /// a name in declaration order. For `type A.T<'a, 'b> with …`, supply
    /// `A.T` as the name and `'a` and `'b` as the two parameters.
    ///
    /// F# checks whether the named type exists, whether you can extend it
    /// here and whether the number of parameters matches its definition.
    ///
    /// # Errors
    ///
    /// Returns [`DeclRefusal::DuplicateTypar`] if two parameters share a name.
    pub fn new(
        name: EntityRef,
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

    pub fn name(&self) -> &EntityRef {
        &self.name
    }

    /// Returns the names the extension uses for the type parameters, in order.
    pub fn typars(&self) -> &[TyparName] {
        &self.typars
    }

    pub fn members(&self) -> &[Member<V>] {
        self.members.as_slice()
    }
}

/// An abstract property or method declaration, also called a slot.
///
/// F# checks the types and whether this declaration conflicts with another
/// member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbstractSlot<V: Version> {
    pub doc: Option<DocComment>,
    pub attributes: Vec<Attribute<V>>,
    pub name: Ident,
    pub signature: SlotSignature<V>,
}

/// What an [`AbstractSlot`] declares, and its types.
///
/// To declare `abstract Count : int` and
/// `abstract Item : key : string -> int with get, set`:
///
/// ```
/// use borzoi_print::names::{EntityName, EntityRef, Ident};
/// use borzoi_print::tree::{
///     AbstractSlot, FileContents, ImplFile, ModuleDecl, ModuleDecls, ParamLabel, SlotAccessors, SlotIndex,
///     SlotParam, SlotSignature, Type, TypeDefn, TypeRepr,
/// };
/// use borzoi_print::print_impl_file;
/// use borzoi_print::vec::Vec1;
/// use borzoi_print::version::V7_0;
///
/// let id = |name: &str| Ident::new(name).unwrap();
/// let named = |name: &str| Type::Name(EntityRef::single(id(name)));
/// let slot = |name, signature| AbstractSlot {
///     doc: None,
///     attributes: vec![],
///     name: id(name),
///     signature,
/// };
///
/// let count = SlotSignature::Property {
///     index: SlotIndex::none(),
///     accessors: SlotAccessors::Get,
///     ty: named("int"),
/// };
/// let key = ParamLabel { attributes: vec![], is_optional: false, name: id("key") };
/// let item = SlotSignature::Property {
///     index: SlotIndex::new(vec![SlotParam { label: Some(key), ty: named("string") }]).unwrap(),
///     accessors: SlotAccessors::GetSet,
///     ty: named("int"),
/// };
/// let slots = Vec1::new(slot("Count", count), vec![slot("Item", item)]);
/// let store = EntityName::new(id("IStore")).unwrap();
/// let store = TypeDefn::new(vec![], None, store, vec![], TypeRepr::Slots(slots)).unwrap();
/// let declarations = ModuleDecls::new(vec![ModuleDecl::Types(Vec1::new(store, vec![]))]);
/// let file: ImplFile<V7_0> = FileContents::AnonModule(declarations.unwrap()).into();
/// assert_eq!(print_impl_file(&file), "\
/// type IStore =
///   abstract Count : (int)
///   abstract Item : key : (string) -> (int) with get, set
/// ");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlotSignature<V: Version> {
    /// `a : int * b : string -> bool`. If the method returns a function, put
    /// the whole function type in `return_type`. For example,
    /// `int -> (string -> bool)` takes one argument and returns a function. To
    /// declare `int -> string -> bool`, supply two groups of parameters, and
    /// `bool` as the return type.
    Method {
        params: SlotParams<V>,
        return_type: Type,
    },
    /// `int`, `int with get, set` or `key : string -> int with get, set`. Name
    /// the property `Item` to give it the syntax `x.[key]`.
    Property {
        index: SlotIndex<V>,
        accessors: SlotAccessors,
        /// The type of the value. If this is `unit` and there is no index, F#
        /// rejects a setter (FS0252).
        ty: Type,
    },
}

/// The accessors that an implementation of an abstract property has to have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotAccessors {
    Get,
    Set,
    GetSet,
}

/// The parameters of an abstract method. For a method with no arguments, use
/// one group that has one parameter, of type `unit`.
///
/// The grouping determines how callers pass arguments. For example,
/// `int * string -> bool` takes two arguments in one group. To accept a
/// single pair, use one parameter of type [`Type::Tuple`]. Its signature
/// is `(int * string) -> bool`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotParams<V: Version>(Vec1<Vec1<SlotParam<V>>>);

impl<V: Version> SlotParams<V> {
    /// Checks the parameter names and whether optional parameters are allowed.
    ///
    /// # Errors
    ///
    /// Returns [`DeclRefusal::DuplicateParameter`] if a name occurs twice,
    /// even across groups. Returns [`DeclRefusal::OptionalInCurried`] if
    /// any parameter is optional and there is more than one group.
    pub fn new(groups: Vec1<Vec1<SlotParam<V>>>) -> Result<Self, DeclRefusal> {
        let params = || groups.as_slice().iter().flat_map(|group| group.as_slice());
        distinct_labels(params())?;
        let mut labels = params().filter_map(|param| param.label.as_ref());
        if let (2.., Some(label)) = (
            groups.as_slice().len(),
            labels.find(|label| label.is_optional),
        ) {
            return Err(DeclRefusal::OptionalInCurried(label.name.clone()));
        }
        Ok(SlotParams(groups))
    }

    pub fn groups(&self) -> &[Vec1<SlotParam<V>>] {
        self.0.as_slice()
    }
}

/// The index of an abstract property, with a parameter for each argument in
/// the brackets of `x.[i, j]`. Use [`Self::none`] for a property that has no
/// index.
///
/// An index of one `unit` is not the same as none: F# takes it for none in a
/// getter but not in a setter, and so rejects a property that has both
/// (FS0436).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotIndex<V: Version>(Vec<SlotParam<V>>);

impl<V: Version> SlotIndex<V> {
    /// # Errors
    ///
    /// Returns [`DeclRefusal::DuplicateParameter`] if a name occurs twice.
    pub fn new(params: Vec<SlotParam<V>>) -> Result<Self, DeclRefusal> {
        distinct_labels(params.iter())?;
        Ok(SlotIndex(params))
    }

    pub fn none() -> Self {
        SlotIndex(Vec::new())
    }

    pub fn params(&self) -> &[SlotParam<V>] {
        &self.0
    }
}

fn distinct_labels<'a, V: Version>(
    params: impl Iterator<Item = &'a SlotParam<V>>,
) -> Result<(), DeclRefusal> {
    let names = params.filter_map(|param| param.label.as_ref().map(|label| &label.name));
    match first_duplicate(names) {
        Some(name) => Err(DeclRefusal::DuplicateParameter(name.clone())),
        None => Ok(()),
    }
}

/// A parameter of an abstract method, or of the index of an abstract property. Set `label` to `None`
/// for a type alone, such as `int`, or supply a label for `?x : int`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotParam<V: Version> {
    pub label: Option<ParamLabel<V>>,
    pub ty: Type,
}

/// The name, attributes and optional `?` before a parameter's type.
/// For example, in `[<A>] ?x : int`, the label is `[<A>] ?x`.
/// F# requires a name for optional parameters and parameters with attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamLabel<V: Version> {
    /// F# checks which attributes can appear on parameters.
    pub attributes: Vec<Attribute<V>>,
    /// Set this to `true` if callers may omit the argument. For `?x : int`,
    /// supply `int` as [`SlotParam::ty`]. F# wraps it in an option.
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
    /// Returns the part of the declaration shared by static and instance
    /// members, including the name, parameters and body.
    pub fn defn(&self) -> &MemberDefn<V> {
        match self {
            Member::Static(member) => member,
            Member::Instance(of) => &of.member,
        }
    }
}

/// An instance member. In `member this.M x = x`, `self_id` names `this`
/// and `member` describes `M x = x`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceMember<V: Version> {
    pub self_id: SelfId<V>,
    pub member: MemberDefn<V>,
}

/// The name an instance member uses to refer to its receiver.
///
/// Choose a name distinct from the parameters. [`MemberParams::new`] does
/// not check the receiver's name. F# rejects `member this.M this = …`
/// (FS0038). In `member this.M ((this, x)) = …` the inner pattern binds
/// `this`, so the body sees the first tuple element as `this`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelfId<V: Version> {
    /// `this`, or any other name.
    Name(Ident),
    /// Use `_` if the body doesn't need the receiver (F# 4.7 or later).
    Underscore(V::SingleUnderscorePattern),
}

/// The definition shared by static and instance members. For example,
/// `M (a, b) : int = a + b` can follow `static member` or `member this.`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberDefn<V: Version> {
    /// F# accepts a comment on a member of an [`Expr::Object`], but ignores it.
    /// It gives the comment of a property to both accessors.
    pub doc: Option<DocComment>,
    /// The attributes of a method or property. F# doesn't copy the ones on
    /// a property to the methods that it compiles the accessors to.
    pub attributes: Vec<Attribute<V>>,
    pub name: Ident,
    pub body: MemberBody<V>,
}

/// What follows the name of a member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberBody<V: Version> {
    /// A method, such as `M (a, b) : int = a + b`, or a property that callers
    /// can only read, such as `Count = 0`.
    Expr {
        params: MemberParams<V>,
        /// The return type annotation before the `=`. Other members can use
        /// this type before F# checks the body. An [`Expr::Typed`] annotation
        /// inside the body only takes effect when F# checks that expression.
        return_type: Option<Type>,
        expr: Expr<V>,
    },
    /// A property that says what reading it does, what setting it does, or
    /// both, such as `P with get () = 1 and set (value) = ignore value`.
    Accessors(Box<Accessors<V>>),
}

/// The accessors of a property, at least one and at most one of each kind.
///
/// Name the property `Item` and give it an index to implement `x.[i]`. This
/// implements `abstract Item : string -> int with get, set`:
///
/// ```
/// use borzoi_print::names::{Ident, EntityRef, ValueRef};
/// use borzoi_print::tree::{
///     Accessors, Expr, FileContents, Getter, GetterIndex, ImplFile, InstanceMember, InterfaceImpl,
///     MemberBody, MemberDefn, ModuleDecl, ModuleDecls, NamedType, Pat, SelfId, Setter,
///     SetterParams,
/// };
/// use borzoi_print::version::V7_0;
/// use borzoi_print::print_impl_file;
///
/// let id = |name: &str| Ident::new(name).unwrap();
/// let pat = |name: &str| Pat::Name(ValueRef::single(id(name)));
/// let var = |name: &str| Box::new(Expr::Name(ValueRef::single(id(name))));
///
/// // `find key` and `add key value`.
/// let found = Expr::App { func: var("find"), arg: var("key") };
/// let add_key = Expr::App { func: var("add"), arg: var("key") };
/// let added = Expr::App { func: Box::new(add_key), arg: var("value") };
///
/// let accessors = Accessors::GetSet {
///     get: Getter {
///         index: GetterIndex::new(vec![pat("key")]).unwrap(),
///         return_type: None,
///         body: found,
///     },
///     set: Setter {
///         params: SetterParams::new(vec![pat("key")], pat("value")).unwrap(),
///         return_type: None,
///         body: added,
///     },
/// };
/// let item = InstanceMember {
///     self_id: SelfId::Name(id("this")),
///     member: MemberDefn {
///         doc: None,
///         attributes: vec![],
///         name: id("Item"),
///         body: MemberBody::Accessors(Box::new(accessors)),
///     },
/// };
/// let store = Expr::Object(Box::new(InterfaceImpl {
///     interface: NamedType { name: EntityRef::single(id("IStore")), args: vec![] },
///     members: vec![item],
/// }));
/// let declarations = ModuleDecls::new(vec![ModuleDecl::Expr(store)]).unwrap();
/// let file: ImplFile<V7_0> = FileContents::AnonModule(declarations).into();
/// assert_eq!(print_impl_file(&file), "\
/// ({ new IStore with
///      member this.Item
///        with get ((key)) = (find (key))
///        and set ((key)) ((value)) = (add (key) (value)) })
/// ");
/// ```
///
/// F# checks that the two accessors agree. If only one of them has an index,
/// it reports an error. If the types of their indices differ, it compiles
/// two properties of the same name, as it does for overloaded methods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Accessors<V: Version> {
    Get(Getter<V>),
    Set(Setter<V>),
    /// The printer writes the getter first, so F# infers the types in it first.
    GetSet {
        get: Getter<V>,
        set: Setter<V>,
    },
}

/// What reading a property does, such as `get (key) : int = this.Find key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Getter<V: Version> {
    pub index: GetterIndex<V>,
    /// The type of the property.
    pub return_type: Option<Type>,
    pub body: Expr<V>,
}

/// What setting a property does, such as
/// `set (key) (value) = this.Add (key, value)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setter<V: Version> {
    pub params: SetterParams<V>,
    /// F# requires this to be `unit`, and assumes so if you leave it out.
    /// To give the type of the property, annotate the value: `set (v : int) = …`.
    pub return_type: Option<Type>,
    pub body: Expr<V>,
}

/// The patterns for the index in a getter, with one pattern for each argument
/// in the brackets. Use [`Self::none`] for a property that has no index.
/// For a property `P`, or a property `Item` if there is an index:
///
/// - `get ()` has no patterns, and is read as `x.P`.
/// - `get (i)` has one, and is read as `x.[i]`.
/// - `get (i, j)` has two, and is read as `x.[i, j]`.
/// - `get ((i, j))` has one, a tuple pattern. It is read as `x.[(i, j)]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetterIndex<V: Version>(Vec<Pat<V>>);

impl<V: Version> GetterIndex<V> {
    /// Checks the names that the patterns bind, as [`MemberParams::new`] does.
    ///
    /// # Errors
    ///
    /// Returns a [`PatRefusal`] and the original patterns if a name could
    /// be bound twice or the sides of an or-pattern bind different names.
    pub fn new(pats: Vec<Pat<V>>) -> Result<Self, (PatRefusal, Vec<Pat<V>>)> {
        match params_refusal(&[&pats]) {
            Ok(()) => Ok(GetterIndex(pats)),
            Err(why) => Err((why, pats)),
        }
    }

    /// Declares a getter with no index, `get ()`.
    pub fn none() -> Self {
        GetterIndex(Vec::new())
    }

    pub fn pats(&self) -> &[Pat<V>] {
        &self.0
    }

    pub fn into_pats(self) -> Vec<Pat<V>> {
        self.0
    }
}

/// The patterns in a setter: the index, which is like a [`GetterIndex`], and
/// then the new value. For a property `P`, or a property `Item` if there is
/// an index:
///
/// - `set (v)` has no index, and is called by `x.P <- v`.
/// - `set (i) (v)` has one pattern for the index, and is called by `x.[i] <- v`.
/// - `set (i, j) (v)` has two, and is called by `x.[i, j] <- v`.
///
/// The value is always a single pattern. Use a tuple pattern to take apart
/// a value that is a tuple.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetterParams<V: Version> {
    index: Vec<Pat<V>>,
    value: Pat<V>,
}

impl<V: Version> SetterParams<V> {
    /// Checks the names that the index and the value bind together, as
    /// [`MemberParams::new`] does.
    ///
    /// # Errors
    ///
    /// Returns a [`PatRefusal`] and the original patterns if a name could
    /// be bound twice or the sides of an or-pattern bind different names.
    #[allow(clippy::type_complexity)]
    pub fn new(
        index: Vec<Pat<V>>,
        value: Pat<V>,
    ) -> Result<Self, (PatRefusal, Box<(Vec<Pat<V>>, Pat<V>)>)> {
        match params_refusal(&[&index, std::slice::from_ref(&value)]) {
            Ok(()) => Ok(SetterParams { index, value }),
            Err(why) => Err((why, Box::new((index, value)))),
        }
    }

    /// Returns the patterns for the index, or an empty slice if there is none.
    pub fn index(&self) -> &[Pat<V>] {
        &self.index
    }

    pub fn value(&self) -> &Pat<V> {
        &self.value
    }

    /// Returns the patterns for the index, and the one for the value.
    pub fn into_parts(self) -> (Vec<Pat<V>>, Pat<V>) {
        (self.index, self.value)
    }
}

/// The parameters of a property or method. Use [`Self::none`] for a property.
/// For a method, supply one [`ParamGroup`] per set of arguments.
///
/// F# compiles these three declarations to different method signatures.
///
/// - `M (a, b)` takes two arguments in a single group.
/// - `M ((a, b))` takes one argument. Put a single tuple pattern in the group.
/// - `M (a) (b)` is curried. Supply two groups of one argument each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberParams<V: Version>(Vec<ParamGroup<V>>);

/// One group of a member's parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParamGroup<V: Version> {
    /// A group written `()`. As the only group, it declares a method that
    /// takes no arguments. In a curried method it takes a `unit` argument.
    Unit,
    /// One or more argument patterns. For a method that takes one `unit`
    /// value, use a single `()` pattern here to declare `M (())`.
    Args(Vec1<Pat<V>>),
}

impl<V: Version> ParamGroup<V> {
    /// Returns the patterns in order, or an empty slice for [`Self::Unit`].
    pub fn args(&self) -> &[Pat<V>] {
        match self {
            ParamGroup::Unit => &[],
            ParamGroup::Args(args) => args.as_slice(),
        }
    }
}

impl<V: Version> MemberParams<V> {
    /// Checks the names bound by all the parameter groups together.
    ///
    /// # Errors
    ///
    /// Returns a [`PatRefusal`] and the original groups if a name could
    /// be bound twice or the sides of an or-pattern bind different names.
    /// As with [`Params`], the check can reject patterns that F# accepts.
    pub fn new(groups: Vec<ParamGroup<V>>) -> Result<Self, (PatRefusal, Vec<ParamGroup<V>>)> {
        let args: Vec<&[Pat<V>]> = groups.iter().map(ParamGroup::args).collect();
        match params_refusal(&args) {
            Ok(()) => Ok(MemberParams(groups)),
            Err(why) => Err((why, groups)),
        }
    }

    /// Declares a property such as `member this.Count = 0`.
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

/// A field in a record definition, such as `mutable Count : int`.
/// F# checks whether the field's attributes are valid here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordField<V: Version> {
    pub doc: Option<DocComment>,
    pub attributes: Vec<Attribute<V>>,
    pub is_mutable: bool,
    pub name: Ident,
    pub ty: Type,
}

/// One case of a discriminated union, such as `Empty` or `Point of int * int`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnionCase {
    doc: Option<DocComment>,
    name: UnionCaseName,
    fields: Vec<UnionField>,
}

impl UnionCase {
    /// Builds a union case. Pass an empty vector for a case without fields.
    ///
    /// # Errors
    ///
    /// Returns a [`DeclRefusal`] if the case is named `Tags`, a field type
    /// contains `_` or two fields have the same name. F# names a single
    /// unnamed field `Item`. With several fields, it uses each field's
    /// position, starting at `Item1`. For example, `Point of int * Item1 : int`
    /// gives both fields the name `Item1`.
    pub fn new(name: UnionCaseName, fields: Vec<UnionField>) -> Result<Self, DeclRefusal> {
        if name.as_str() == "Tags" {
            return Err(DeclRefusal::CaseNamedTags);
        }
        let n = fields.len();
        check_field_types_and_names(&fields, |i| {
            if n == 1 {
                "Item".to_owned()
            } else {
                format!("Item{}", i + 1)
            }
        })?;
        Ok(UnionCase {
            doc: None,
            name,
            fields,
        })
    }

    /// Replaces the documentation, which is `None` for a new case.
    pub fn with_doc(mut self, doc: Option<DocComment>) -> Self {
        self.doc = doc;
        self
    }

    pub fn doc(&self) -> Option<&DocComment> {
        self.doc.as_ref()
    }

    pub fn name(&self) -> &UnionCaseName {
        &self.name
    }

    pub fn fields(&self) -> &[UnionField] {
        &self.fields
    }
}

/// An exception declaration, such as `exception InvalidPort of int`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExceptionDefn {
    doc: Option<DocComment>,
    name: ExceptionName,
    fields: Vec<UnionField>,
}

impl ExceptionDefn {
    /// Declares an exception. Pass an empty vector for an exception without fields.
    ///
    /// # Errors
    ///
    /// Returns a [`DeclRefusal`] if any field type contains a type variable
    /// or `_`, or if two fields have the same name. F# assigns names by
    /// position to unnamed fields, starting at `Data0`. For example,
    /// `exception E of int * Data0 : int` gives both fields the name `Data0`.
    pub fn new(name: ExceptionName, fields: Vec<UnionField>) -> Result<Self, DeclRefusal> {
        // An exception declares no type parameters.
        let mut used = Vec::new();
        fields.iter().for_each(|f| f.ty.typars(&mut used));
        if let Some(t) = used.into_iter().next() {
            return Err(DeclRefusal::UndeclaredTypar(t));
        }
        check_field_types_and_names(&fields, |i| format!("Data{i}"))?;
        Ok(ExceptionDefn {
            doc: None,
            name,
            fields,
        })
    }

    /// Replaces the documentation, which is `None` for a new exception.
    pub fn with_doc(mut self, doc: Option<DocComment>) -> Self {
        self.doc = doc;
        self
    }

    pub fn doc(&self) -> Option<&DocComment> {
        self.doc.as_ref()
    }

    pub fn name(&self) -> &ExceptionName {
        &self.name
    }

    pub fn fields(&self) -> &[UnionField] {
        &self.fields
    }
}

/// Rejects `_` in field types and duplicate names. For each unnamed field,
/// `generated` maps its zero-based position to the name F# assigns it.
fn check_field_types_and_names(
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

/// A field in a union case or exception. Set `name` to `None` for `int`
/// or supply a name for `x : int`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnionField {
    pub doc: Option<DocComment>,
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
    /// An F# `char` is one UTF-16 code unit and can be a lone surrogate.
    Char(u16),
    String(String),
}

/// An F# single-precision literal stored as its IEEE 754 bits. Equality
/// compares the bits, so `-0.0f` and `0.0f` are distinct and two NaNs with
/// the same bits compare equal.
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

/// An F# double-precision literal stored as its IEEE 754 bits. Equality
/// compares the bits, so `-0.0` and `0.0` are distinct and two NaNs with
/// the same bits compare equal.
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

/// The name or member immediately before the `<` in [`Expr::TypeApp`].
/// For example, `f<int>` gives a type argument to `f`. If you put
/// parentheses around `f`, F# reads the `<` as a comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeAppHead<V: Version> {
    /// `f` or `A.B.f`.
    Name(ValueRef),
    /// The member `M` in `(e).M<int>`.
    Member { expr: Box<Expr<V>>, name: Ident },
}

impl<V: Version> Expr<V> {
    /// Returns `true` for a type application such as `C<int>` and for
    /// a chain of member accesses starting with one, such as `C<int>.A.B`.
    pub fn starts_with_type_app(&self) -> bool {
        // In `C<int>.A.B`, either `C<int>` or `C<int>.A` may name a type.
        // Parentheses around either would force F# to treat it as a value.
        let mut e = self;
        while let Expr::FieldGet { expr, .. } = e {
            e = expr;
        }
        matches!(e, Expr::TypeApp { .. })
    }
}

/// An F# expression for language version `V`.
///
/// When calling a method, choose the variant by what the method takes.
/// For example, to pass a single pair to `M`, use [`Self::App`] with a
/// [`Self::Tuple`] argument. To pass two separate arguments, use
/// [`Self::MethodApp`] with [`Args::Positional`]. The parentheses in
/// `M ((a, b))` and `M (a, b)` let F# distinguish the two calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr<V: Version> {
    Const(Const),
    /// `null`
    Null,
    /// A name or dotted path, `x`, `A.B.c` or `global.A.B.c`.
    Name(ValueRef),
    /// An operator as a value, `( + )`.
    OpValue(Operator),
    /// Applies `func` to a single value, as in `f x`. A tuple counts as
    /// one value. Passing [`Const::Unit`] produces `f (())`.
    App {
        func: Box<Expr<V>>,
        arg: Box<Expr<V>>,
    },
    /// Calls `func` with an argument list, as in `M (a, b, x = c)`.
    /// Use [`Args::Empty`] for a method that takes no arguments, `M ()`.
    MethodApp {
        func: Box<Expr<V>>,
        args: Args<V>,
    },
    /// Calls a constructor with `new`, as in `new T<int> (a, b)`.
    /// [`Self::App`] and [`Self::MethodApp`] can call a constructor by
    /// name, but F# warns if you omit `new` for a disposable type (FS0760).
    New {
        ty: NamedType,
        args: Box<ConstructorArgs<V>>,
    },
    /// Applies a prefix operator to its operand. For example, `-x` calls
    /// the unary operator `~-` (see [`PrefixOperator::applies`]). Applying
    /// the operator value `(-)` to `x` gives a function that subtracts
    /// its argument from `x`.
    ///
    /// For the literal `-1`, use `Expr::Const(Const::Int32(-1))`. Applying
    /// the prefix operator to `1` can give a different result if the
    /// program defines its own `~-`.
    Prefix {
        op: PrefixOperator,
        arg: Box<Expr<V>>,
    },
    /// Applies an operator between two operands, as in `a + b`.
    Infix {
        op: InfixOperator,
        lhs: Box<Expr<V>>,
        rhs: Box<Expr<V>>,
    },
    /// `a, b`
    Tuple(Vec2<Expr<V>>),
    /// A list. Use `None` for `[]`.
    List(Option<Box<ListBody<V>>>),
    /// An array. Use `None` for `[||]`.
    Array(Option<Box<ListBody<V>>>),
    /// Creates a record, as in `{ A = a }`. Supply `copy` to update a
    /// copy of an existing record, as in `{ r with A = a }`.
    Record {
        copy: Option<Box<Expr<V>>>,
        fields: Vec1<(LongIdent, Expr<V>)>,
    },
    /// Reads a member of an expression's value, as in `(e).f`.
    /// Use [`Self::Name`] for a qualified name such as `A.B.c`.
    FieldGet {
        expr: Box<Expr<V>>,
        field: Ident,
    },
    /// Looks up a value using one index. A tuple index gives `e.[(i, j)]`.
    /// F# would read `e.[i, j]` as two separate indices.
    Index {
        expr: Box<Expr<V>>,
        index: Box<Expr<V>>,
    },
    /// Takes a slice such as `xs.[a .. b]`. Omit `from` to start at the
    /// beginning or `to` to continue to the end. Omit both for `xs.[*]`.
    Slice {
        expr: Box<Expr<V>>,
        from: Option<Box<Expr<V>>>,
        to: Option<Box<Expr<V>>>,
    },
    /// Creates an object that implements one interface, as in
    /// `{ new IDisposable with member this.Dispose() = () }`.
    /// The interface's type arguments may include `_` or type variables
    /// that F# can infer from the expression.
    Object(Box<InterfaceImpl<V>>),
    /// Supplies type arguments to a name or member, as in `f<int>` or
    /// `(e).M<int>`. You can also use `C<int>` as the target of a
    /// constructor call or a static member access such as `C<int>.S`.
    TypeApp {
        head: TypeAppHead<V>,
        args: Vec1<Type>,
    },
    /// Assigns a value to a name or path, as in `point.X <- 1`.
    Set {
        target: ValueRef,
        value: Box<Expr<V>>,
    },
    /// `fun p1 p2 -> e`
    Lambda {
        params: Params<V>,
        body: Box<Expr<V>>,
    },
    /// A function that matches its argument against the clauses,
    /// as in `function | Some x -> x | None -> 0`.
    Function(Vec1<MatchClause<V>>),
    /// Matches `scrutinee` against the clauses in order, as in
    /// `match value with | Some x -> x | None -> 0`.
    Match {
        scrutinee: Box<Expr<V>>,
        clauses: Vec1<MatchClause<V>>,
    },
    /// A conditional. Use `None` for `else_branch` to omit the `else`.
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
    /// Evaluates two expressions in order and returns the second result, `a; b`.
    Sequential(Box<Expr<V>>, Box<Expr<V>>),
    /// Annotates an expression with a type, as in `x : int`.
    Typed {
        expr: Box<Expr<V>>,
        ty: Type,
    },
    /// Tests the runtime type of a value, as in `x :? string`.
    TypeTest {
        expr: Box<Expr<V>>,
        ty: Type,
    },
    /// Converts a value to a supertype, as in `x :> obj`.
    Upcast {
        expr: Box<Expr<V>>,
        ty: Type,
    },
    /// Casts a value to a subtype at runtime, as in `x :?> string`.
    Downcast {
        expr: Box<Expr<V>>,
        ty: Type,
    },
    /// Prepends one element to a list, as in `x :: xs`.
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
    /// A shorthand function such as `_.A.B`, equivalent to
    /// `fun x -> x.A.B` (F# 8 or later).
    DotLambda {
        gate: V::AccessorFunctionShorthand,
        path: LongIdent,
    },
    /// A computation expression such as `async { return 1 }`.
    /// See [`Context`] for the rules that apply to `seq { … }`.
    Computation {
        builder: Box<Expr<V>>,
        body: Box<Comp<V, InBuilder>>,
    },
}

/// Determines which statements you can put in a [`Comp`].
///
/// Use [`InBuilder`] for a computation expression such as `async { return 1 }`.
/// Use [`InCollection`] for a list or array comprehension such as `[yield 1]`.
/// A comprehension can contain `yield` but can't contain `return` or `let!`.
/// Some statements also depend on the target [F# version](crate::version).
///
/// Avoid using FSharp.Core's `seq` as the builder in [`Expr::Computation`].
/// F# applies the rules for sequence expressions to `seq { … }`. The tree
/// can't resolve the name `seq`, so it applies the usual builder rules.
pub trait Context:
    sealed::Sealed + Debug + Clone + Copy + PartialEq + Eq + Hash + Send + Sync + 'static
{
    /// Allows `let!`, `use!`, `do!`, `match!`, `while!`, `return` and `return!`
    /// in a builder.
    type Bang: Gate;

    /// Allows `try … with` in a builder at every version and in a list or
    /// array comprehension from F# 8 onwards.
    type TryWith<V: Version>: Gate;

    /// Allows an expression statement that [needs parentheses](needs_parentheses)
    /// in a list or array comprehension from F# 4.7 onwards.
    type ParenExpr<V: Version>: Gate;

    /// Whether the body is enclosed in braces, as in `async { … }`.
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

/// The contents of a list or array. For an empty list or array, pass `None`
/// to [`Expr::List`] or [`Expr::Array`].
///
/// Choose [`Self::Elements`] when each expression contributes one element.
/// For example, `[(do ())]` contains one value, `()`. Choose [`Self::Comp`]
/// when statements determine which values to yield. For example, `[do ()]`
/// runs the statement and yields no values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListBody<V: Version> {
    /// The elements of a literal such as `[a; b]`. The printer puts
    /// parentheses around each element.
    Elements(Vec1<Expr<V>>),
    /// A range such as `[1 .. 10]` or `[|2 .. 2 .. 10|]`.
    Range(Range<V>),
    /// A comprehension such as `[for x in xs do yield x * x]`.
    Comp(ListComp<V>),
}

/// A list or array comprehension that F# can distinguish from a literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListComp<V: Version>(Comp<V, InCollection>);

impl<V: Version> ListComp<V> {
    /// Checks that F# will read `comp` as a comprehension at version `V`.
    /// For example, `[yield x]` is a comprehension. For `[x]`, use
    /// [`ListBody::Elements`].
    ///
    /// Returns the original body in `Err` if F# would read it as a literal.
    /// Before F# 4.7 this also rules out an `if` without a yield among
    /// ordinary expressions (FS0035). To include a conditional value as
    /// one element, put [`Expr::IfThenElse`] in [`ListBody::Elements`].
    pub fn new(comp: Comp<V, InCollection>) -> Result<Self, Box<Comp<V, InCollection>>> {
        if reads_as_literal(&comp) {
            return Err(Box::new(comp));
        }
        Ok(ListComp(comp))
    }

    /// Skips the check so tests can ask the F# compiler how it treats
    /// a body that [`ListComp::new`] rejects.
    #[cfg(feature = "test-support")]
    pub fn unchecked(comp: Comp<V, InCollection>) -> Self {
        ListComp(comp)
    }

    /// Borrows the body of the comprehension.
    pub fn comp(&self) -> &Comp<V, InCollection> {
        &self.0
    }

    /// Returns the body so you can reuse its statements.
    pub fn into_comp(self) -> Comp<V, InCollection> {
        self.0
    }
}

/// Would F# treat every statement as an element of a literal?
fn reads_as_literal<V: Version>(comp: &Comp<V, InCollection>) -> bool {
    // Follow FCS's IsSimpleSemicolonSequenceElement. A binding or a bare
    // `do` makes this a comprehension. Before implicit yields, an `if`
    // with no yield in either branch could still count as an element.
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

/// Does the body pass the F# 4.6 compiler's `YieldFree` check?
fn yield_free<V: Version, K: Context>(comp: &Comp<V, K>) -> bool {
    comp.init.iter().all(|item| match item {
        CompItem::Stmt(s) => yield_free_stmt(s),
        _ => true,
    }) && yield_free_stmt(&comp.last)
}

fn yield_free_stmt<V: Version, K: Context>(s: &Stmt<V, K>) -> bool {
    // YieldFree treats a bare `do` like a yield even though it produces no element.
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

/// The body of a computation expression or a collection comprehension.
/// Each binding is in scope for everything that follows it. The body must
/// end with a statement.
///
/// For example, suppose an `async` block binds `let! x = work` and then
/// runs `return x`. Put a [`CompItem::LetBang`] in `init` and a
/// [`Stmt::Return`] in `last`. Use [`Comp::stmt`] for a single statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comp<V: Version, K: Context> {
    /// Statements and bindings before the final statement, in source order.
    pub init: Vec<CompItem<V, K>>,
    /// The final statement, such as `return x`.
    pub last: Stmt<V, K>,
}

impl<V: Version, K: Context> Comp<V, K> {
    /// Creates a body containing just `last`.
    pub fn stmt(last: Stmt<V, K>) -> Self {
        Comp {
            init: Vec::new(),
            last,
        }
    }
}

/// A binding or statement before the final statement of a [`Comp`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompItem<V: Version, K: Context> {
    Stmt(Stmt<V, K>),
    /// `let …`
    Let(LocalBindings<V>),
    /// `use x = e`
    Use(UseBinding<V>),
    /// A `let!` binding and any `and!` bindings in the same group.
    LetBang(LetBang<V, K>),
    /// `use! x = e`
    UseBang(UseBang<V, K>),
}

/// A `use` binding in a computation expression or a comprehension.
/// All supported versions allow both `use x = e` and `use _ = e` here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseBinding<V: Version> {
    /// F# accepts a comment here, but doesn't show it.
    pub doc: Option<DocComment>,
    pub name: UseName<Available>,
    pub value: Expr<V>,
}

/// The name or wildcard in a `use` or `use!` binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UseName<G: Gate> {
    /// Bind the resource to a name, as in `use stream = openFile path`.
    Named(ValueName),
    /// Discard the name. For `use! _ = e` this requires F# 10 or later.
    Discard(G),
}

/// One `let!` binding followed by zero or more [`AndBang`] bindings.
/// For example, `let! x = left` followed by `and! y = right` binds both
/// `x` and `y` for the statements that follow the group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LetBang<V: Version, K: Context> {
    gate: K::Bang,
    pat: Pat<V>,
    value: Expr<V>,
    ands: Vec<AndBang<V>>,
}

impl<V: Version, K: Context> LetBang<V, K> {
    /// Checks all the patterns in the binding group together.
    ///
    /// For example, `let! x = left` followed by `and! x = right` binds `x` twice.
    /// If a name is repeated or the two sides of an or-pattern bind
    /// different names, returns the [`PatRefusal`] along with `pat`,
    /// `value` and `ands`.
    #[allow(clippy::type_complexity)]
    pub fn new(
        gate: K::Bang,
        pat: Pat<V>,
        value: Expr<V>,
        ands: Vec<AndBang<V>>,
    ) -> Result<Self, (PatRefusal, Box<(Pat<V>, Expr<V>, Vec<AndBang<V>>)>)> {
        match Bound::refusal(collect_disjoint_bindings(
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

    /// The gate that permits `let!` in this context.
    pub fn gate(&self) -> K::Bang {
        self.gate
    }

    /// The pattern between `let!` and `=`.
    pub fn pat(&self) -> &Pat<V> {
        &self.pat
    }

    /// The expression on the right of the `let!` binding.
    pub fn value(&self) -> &Expr<V> {
        &self.value
    }

    /// The `and!` bindings in source order.
    pub fn ands(&self) -> &[AndBang<V>] {
        &self.ands
    }
}

/// A `use!` binding, such as `use! stream = openAsync path`.
/// F# allows `and!` only after `let!` or another `and!`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseBang<V: Version, K: Context> {
    pub gate: K::Bang,
    pub name: UseName<V::UseBangBindingValueDiscard>,
    pub value: Expr<V>,
}

/// An `and!` binding in a [`LetBang`] group. Requires F# 5 or later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndBang<V: Version> {
    pub gate: V::AndBang,
    pub pat: Pat<V>,
    pub value: Expr<V>,
}

/// An expression used as a statement in a [`Comp`].
///
/// For control flow, prefer the corresponding [`Stmt`] variant. For
/// example, to generate `if ready then return x` in a builder, use
/// [`Stmt::IfThenElse`] with [`Stmt::Return`] in the `then` branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StmtExpr<V: Version, K: Context> {
    expr: Expr<V>,
    context: PhantomData<K>,
}

impl<V: Version, K: Context> StmtExpr<V, K> {
    /// Checks whether the printer can use `expr` as a statement.
    ///
    /// Returns `Err(expr)` if the expression [needs parentheses](needs_parentheses)
    /// and the surrounding body doesn't allow them. Only list and array
    /// comprehensions from F# 4.7 onwards allow those parentheses.
    pub fn new(expr: Expr<V>) -> Result<Self, Expr<V>> {
        if needs_parentheses::<V, K>(&expr) && K::ParenExpr::<V>::WITNESS.is_none() {
            return Err(expr);
        }
        Ok(StmtExpr {
            expr,
            context: PhantomData,
        })
    }

    /// Borrows the expression used as a statement.
    pub fn expr(&self) -> &Expr<V> {
        &self.expr
    }

    /// Returns the original expression.
    pub fn into_expr(self) -> Expr<V> {
        self.expr
    }
}

/// Does `e` need parentheses for F# to read it as an expression statement
/// in context `K`?
///
/// For example, F# can read `a = b` at the start of a builder body as a
/// record field. This function therefore returns `true` for equality in
/// any position in a builder. Use [`StmtExpr::new`] to check whether the
/// context and F# version allow the required parentheses.
pub fn needs_parentheses<V: Version, K: Context>(e: &Expr<V>) -> bool {
    match e {
        // Without parentheses, F# treats control flow as a statement in
        // its own right and rejects a type annotation such as `x : int`.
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

/// A statement in a computation expression or a collection comprehension.
/// The [`Context`] determines which variants are available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stmt<V: Version, K: Context> {
    /// An expression statement, such as `do log x`, or an implicit yield.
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
    /// `while! c do b done` in a builder, from F# 8 onwards.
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

/// The expression or range after `in` in a `for` loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForSource<V: Version> {
    /// An expression such as `items` in `for x in items do …`.
    Expr(Expr<V>),
    /// A range such as `1 .. 10` in `for x in 1 .. 10 do …`.
    Range(Range<V>),
}

/// A range for [`ListBody::Range`] or [`ForSource::Range`].
/// Leave `step` as `None` for `1 .. 5` or supply it for `1 .. 2 .. 5`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Range<V: Version> {
    pub from: Expr<V>,
    pub step: Option<Expr<V>>,
    pub to: Expr<V>,
}

/// A branch in a computation expression or comprehension, such as
/// `| Some x when x > 0 -> yield x`. The body can contain several statements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompClause<V: Version, K: Context> {
    pub pat: LinearPat<V>,
    pub guard: Option<Expr<V>>,
    pub body: Comp<V, K>,
}

/// The direction of an integer `for` loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ForDirection {
    /// Count up, as in `for i = 1 to 10 do …`.
    To,
    /// Count down, as in `for i = 10 downto 1 do …`.
    Downto,
}

/// A branch with an expression as its result, such as
/// `| Some x when x > 0 -> x`. For a branch that contains statements,
/// use [`CompClause`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchClause<V: Version> {
    pub pat: LinearPat<V>,
    pub guard: Option<Expr<V>>,
    pub result: Expr<V>,
}

/// An F# pattern, such as `Some x` in `match value with Some x -> x | None -> 0`.
/// Use [`LinearPat::new`] to check the variable bindings in a single pattern
/// or [`Params::new`] to check a whole parameter list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pat<V: Version> {
    /// The wildcard `_` matches any value without binding a name.
    Wildcard,
    /// A name or dotted path, such as `x`, `Red`, `A.B` or `global.A.B`. The F# compiler
    /// uses the names in scope to decide whether `Red` matches a union case
    /// or binds a variable.
    Name(ValueRef),
    /// A union case, exception or active pattern with arguments.
    /// For `Some x`, put `x` in `last` and leave `exprs` empty.
    /// For a parameterised active pattern such as `MultipleOf 3 x`, put
    /// `3` in `exprs` and `x` in `last`.
    Ctor {
        name: ValueRef,
        exprs: Vec<ExprArg<V>>,
        last: Box<Pat<V>>,
    },
    /// Match a constant, such as `42`.
    Const(Const),
    /// `null`
    Null,
    /// `a, b`
    Tuple(Vec2<Pat<V>>),
    /// `[a; b]`
    List(Vec<Pat<V>>),
    /// `[|a; b|]`
    Array(Vec<Pat<V>>),
    /// `head :: tail` matches a nonempty list.
    Cons {
        head: Box<Pat<V>>,
        tail: Box<Pat<V>>,
    },
    /// `p : t`
    Typed { pat: Box<Pat<V>>, ty: Type },
    /// `p as q`. For example, `:? string as text` binds `text` as a string.
    As { pat: Box<Pat<V>>, alias: AsAlias<V> },
    /// `p | q`. Both alternatives must bind the same names.
    Or(Box<Pat<V>>, Box<Pat<V>>),
    /// `p & q` matches a value only if both patterns match it.
    Ands(Vec2<Pat<V>>),
    /// Match selected fields of a record, as in `{ Age = age }`.
    Record(Vec1<(LongIdent, Pat<V>)>),
    /// A type test, as in `:? string`.
    IsInst(Type),
}

impl<V: Version> Pat<V> {
    /// Appends simple names and variable aliases to `out` in source order.
    /// Includes names that might resolve to a union case, active pattern
    /// or literal, as well as names in active pattern arguments.
    fn names(&self, out: &mut Vec<Ident>) {
        // Keep pending visits on an explicit stack. Deeply nested patterns
        // must not exhaust the call stack during validation.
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
                Pat::Name(name) => out.extend(name.as_single().cloned()),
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

    /// Checks for names that make an alias invalid or ambiguous.
    fn contains_ambiguous_alias_name(&self) -> bool {
        let one = |p: &Pat<V>| p.contains_ambiguous_alias_name();
        match self {
            Pat::Name(name) => name.as_single().is_some_and(|only| {
                let text = only.as_str();
                crate::names::is_active_pattern_spelling(text)
                    || !(text.starts_with(|c: char| c.is_ascii())
                        || VarName::new(only.clone()).is_ok()
                        || crate::names::leads_stably_uppercase(text))
            }),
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

/// An argument before the last pattern in [`Pat::Ctor`].
///
/// Suppose `MultipleOf` is an active pattern that takes a divisor.
/// In `MultipleOf divisor x`, F# uses the existing value of `divisor`
/// and binds the result to `x`. Wrap `divisor` in an [`ExprArg`] and
/// put `x` in `last`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExprArg<V: Version>(Pat<V>);

impl<V: Version> ExprArg<V> {
    /// Checks whether F# can interpret the pattern as an expression.
    /// For example, a name or a constant works, but a wildcard does not.
    /// Returns the original pattern in `Err` if the check fails (FS0723).
    pub fn new(pat: Pat<V>) -> Result<Self, Box<Pat<V>>> {
        if reads_as_expression(&pat) {
            Ok(ExprArg(pat))
        } else {
            Err(Box::new(pat))
        }
    }

    /// Borrows the original pattern.
    pub fn pat(&self) -> &Pat<V> {
        &self.0
    }
}

/// Can F# use `pat` as an argument to an active pattern?
fn reads_as_expression<V: Version>(pat: &Pat<V>) -> bool {
    // FCS first parses these arguments as patterns. ConvSynPatToSynExpr
    // then converts the whole argument, including each nested pattern.
    match pat {
        Pat::Name(_) | Pat::Const(_) | Pat::Null => true,
        Pat::Tuple(ps) => ps.as_slice().iter().all(reads_as_expression),
        Pat::List(ps) | Pat::Array(ps) => ps.iter().all(reads_as_expression),
        Pat::Typed { pat, .. } => reads_as_expression(pat),
        // Every earlier argument has already passed ExprArg::new.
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

/// The right side of `as` in a pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsAlias<V: Version> {
    /// A variable, as in `Some x as whole`. This works at every version.
    Var(VarName),
    /// A second pattern, such as `(x, y)` in `pair as (x, y)`, from F# 6.
    Pat(AliasPat<V>),
}

/// A pattern on the right of `as` in F# 6 or later. For a variable such as
/// `x` in `p as (x)`, use [`AsAlias::Var`] even when it has parentheses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasPat<V: Version> {
    gate: V::NonVariablePatternsToRightOfAsPatterns,
    pat: Box<Pat<V>>,
}

impl<V: Version> AliasPat<V> {
    /// Checks whether `pat` can be used as [`AsAlias::Pat`].
    ///
    /// Returns `pat` in `Err` for a single name unless it starts with a
    /// [recognised capital letter](crate::names::leads_stably_uppercase).
    /// Also rejects a pattern containing a simple name that looks like
    /// an active pattern definition or whose initial letter Borzoi and
    /// the F# compiler may classify differently.
    pub fn new(
        gate: V::NonVariablePatternsToRightOfAsPatterns,
        pat: Pat<V>,
    ) -> Result<Self, Box<Pat<V>>> {
        // FCS rejects an active pattern definition here because the value
        // isn't a function (FS1209). FCS and Borzoi also use different
        // Unicode tables to decide whether a name starts with a capital
        // (#1053), which affects whether it can name a constructor.
        let bare_var = match &pat {
            Pat::Name(name) => name
                .as_single()
                .is_some_and(|only| !crate::names::leads_stably_uppercase(only.as_str())),
            _ => false,
        };
        let refused = bare_var || pat.contains_ambiguous_alias_name();
        if refused {
            Err(Box::new(pat))
        } else {
            Ok(AliasPat {
                gate,
                pat: Box::new(pat),
            })
        }
    }

    /// The gate that permits a pattern after `as` in this F# version.
    pub fn gate(&self) -> V::NonVariablePatternsToRightOfAsPatterns {
        self.gate
    }

    /// Borrows the pattern after `as`.
    pub fn pat(&self) -> &Pat<V> {
        &self.pat
    }
}

/// Why the pattern or group of patterns failed the binding check.
/// If both problems occur, the check reports [`Self::BoundTwice`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PatRefusal {
    /// A name would be bound twice, as in `(x, x)` (FS0038), or might
    /// clash with a parameter name generated by the F# compiler.
    BoundTwice,
    /// The alternatives bind different names, as in `Some x | None` (FS0018).
    SidesBindDifferently,
}

/// The names a pattern binds. `sides_differ` records whether any
/// or-pattern within it binds different names on the two sides.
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

    /// Reports a duplicate name first, even if an or-pattern also fails.
    fn refusal(bound: Result<Bound, Ident>) -> Result<(), PatRefusal> {
        match bound {
            Err(_) => Err(PatRefusal::BoundTwice),
            Ok(b) if b.sides_differ => Err(PatRefusal::SidesBindDifferently),
            Ok(_) => Ok(()),
        }
    }
}

/// How to count a name like `Red` that could be a variable or a
/// union case. F# considers an existing union case, exception, active
/// pattern case or literal only if the name starts with a capital.
#[derive(Clone, Copy)]
enum Counted {
    /// Ignore names that [start with a capital](crate::names::leads_stably_uppercase).
    /// For example, `Red | _` binds different names only if `Red`
    /// doesn't resolve to an existing case or literal.
    Bound,
    /// Count even `Red`, since it could bind a variable.
    MayBeBound,
}

/// Collects the names `pat` binds, or returns the first duplicate.
fn collect_bindings<V: Version>(pat: &Pat<V>, counted: Counted) -> Result<Bound, Ident> {
    collect_disjoint_bindings([pat], counted)
}

/// One step in [`collect_disjoint_bindings`].
enum BoundStep<'a, V: Version> {
    /// Push the names this pattern binds.
    Bound(&'a Pat<V>),
    /// Combine the top two sets, rejecting any name they share.
    Apart,
    /// Combine the two alternatives of an or-pattern, recording
    /// whether they bind different names.
    Either,
}

/// For each pattern in order, collect its names and check that none
/// have already been bound.
fn queue_disjoint_patterns<'a, V: Version + 'a>(
    steps: &mut Vec<BoundStep<'a, V>>,
    pats: impl IntoIterator<Item = &'a Pat<V>, IntoIter: DoubleEndedIterator>,
) {
    for pat in pats.into_iter().rev() {
        steps.extend([BoundStep::Apart, BoundStep::Bound(pat)]);
    }
}

/// Collects names across patterns that must bind distinct variables.
/// Returns the first name bound twice.
fn collect_disjoint_bindings<'a, V: Version + 'a>(
    pats: impl IntoIterator<Item = &'a Pat<V>, IntoIter: DoubleEndedIterator>,
    counted: Counted,
) -> Result<Bound, Ident> {
    let none = || Bound::of(HashSet::new());
    // Patterns can be too deep to walk recursively, even in an optimised
    // build (tests/all/stack_bound.rs). Store pending steps and their
    // results on two explicit stacks.
    let mut sets = vec![none()];
    let mut steps = Vec::new();
    queue_disjoint_patterns(&mut steps, pats);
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
                    // FCS's TcPatOr starts each alternative with the same
                    // set of names and compares the two resulting sets
                    // (FS0018). We can compare just the names added here.
                    // If either side repeats a name from the surrounding
                    // pattern, merging the union with that pattern will
                    // report the duplicate (FS0038) first.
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
        // Each pattern contributes one set once all its steps have run.
        match pat {
            Pat::Name(name) => sets.push(Bound::of(match name.as_single() {
                Some(only) => match counted {
                    // When Unicode versions disagree, count the name.
                    // This can reject `Ā | _` even if F# recognises
                    // `Ā` as a literal (#1457).
                    Counted::Bound if crate::names::leads_stably_uppercase(only.as_str()) => {
                        HashSet::new()
                    }
                    Counted::Bound | Counted::MayBeBound => HashSet::from([only.clone()]),
                },
                None => HashSet::new(),
            })),
            Pat::Wildcard | Pat::Const(_) | Pat::Null | Pat::IsInst(_) => sets.push(none()),
            // A union case or exception takes one argument. For an active
            // pattern, earlier arguments are expressions. Counting the
            // last as a pattern can reject `Ap x | _` if `Ap` takes `x`
            // as an expression too (#1449).
            Pat::Ctor { last, .. } => steps.push(BoundStep::Bound(last)),
            Pat::Typed { pat, .. } => steps.push(BoundStep::Bound(pat)),
            Pat::Tuple(ps) | Pat::Ands(ps) => {
                sets.push(none());
                queue_disjoint_patterns(&mut steps, ps.as_slice());
            }
            Pat::List(ps) | Pat::Array(ps) => {
                sets.push(none());
                queue_disjoint_patterns(&mut steps, ps);
            }
            Pat::Cons { head, tail } => {
                sets.push(none());
                queue_disjoint_patterns(&mut steps, [&**head, &**tail]);
            }
            Pat::Record(fields) => {
                sets.push(none());
                queue_disjoint_patterns(&mut steps, fields.as_slice().iter().map(|(_, p)| p));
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

/// Could `pat` bind more than one value in some scope?
fn may_bind_several<V: Version>(pat: &Pat<V>) -> bool {
    // A duplicate stops the count early. For example, in `(Red, Red, x, y)`,
    // `Red` may be a case, and we haven't counted `x` or `y` yet.
    collect_bindings(pat, Counted::MayBeBound).map_or(true, |b| b.names.len() >= 2)
}

/// Combines two sets of names, or returns a name they share.
fn disjoint_union(a: Bound, b: Bound) -> Result<Bound, Ident> {
    // Move the smaller set into the larger one. Each move at least
    // doubles the size of the set a name belongs to, so checking n
    // names takes O(n log n) work.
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

/// A pattern for a match clause, a `for` loop or a `let` binding.
///
/// Each variable can occur only once on any path through the pattern.
/// For example, `(x, x)` binds `x` twice. In `Ok x | Error x`, only
/// one branch matches at a time, so `x` is bound once. Both branches
/// must bind the same names, which rules out `Some x | None`.
///
/// The check skips simple names starting with a
/// [recognised capital letter](crate::names::leads_stably_uppercase).
/// For example, whether `Red` in `Red | _` names a union case or binds
/// a new variable depends on what's in scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinearPat<V: Version>(Pat<V>);

impl<V: Version> LinearPat<V> {
    /// Checks the variable bindings. On failure, returns both the
    /// [reason](PatRefusal) and the original pattern.
    ///
    /// ```
    /// use borzoi_print::names::{Ident, ValueRef};
    /// use borzoi_print::tree::{LinearPat, Pat, PatRefusal};
    /// use borzoi_print::vec::Vec2;
    /// use borzoi_print::version::V8_0;
    ///
    /// let x = Pat::<V8_0>::Name(ValueRef::single(Ident::new("x").unwrap()));
    /// let pair = Pat::Tuple(Vec2::new(x.clone(), x, vec![]));
    /// let (reason, original) = LinearPat::new(pair.clone()).unwrap_err();
    /// assert_eq!(reason, PatRefusal::BoundTwice);
    /// assert_eq!(*original, pair);
    /// ```
    pub fn new(pat: Pat<V>) -> Result<Self, (PatRefusal, Box<Pat<V>>)> {
        match Bound::refusal(collect_bindings(&pat, Counted::Bound)) {
            Ok(()) => Ok(LinearPat(pat)),
            Err(why) => Err((why, Box::new(pat))),
        }
    }

    /// Borrows the checked pattern.
    pub fn pat(&self) -> &Pat<V> {
        &self.0
    }

    /// Returns the pattern so you can reuse it elsewhere.
    pub fn into_pat(self) -> Pat<V> {
        self.0
    }
}

/// Checks for conflicting names across function, lambda or member parameters.
/// A group represents one parameter. It can contain several patterns for
/// a tuple of member arguments, or none for `()`.
fn params_refusal<V: Version>(groups: &[&[Pat<V>]]) -> Result<(), PatRefusal> {
    // TcSimplePats assigns names like _arg1 to patterns and unitVar2 to
    // unit arguments. We can't predict the suffix from the parameters,
    // so reserve every name of either form.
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
    // FCS reserves names from the first parameter for the rest of the
    // parameter list (collectBoundIdTextsFromPat). Reserve all its simple
    // names, even those under a type annotation that FCS skips. A capitalised
    // name here can't collide with a later name counted by Counted::Bound.
    let mut spelled = Vec::new();
    first.iter().for_each(|p| p.names(&mut spelled));
    let first =
        collect_disjoint_bindings(*first, Counted::Bound).map_err(|_| PatRefusal::BoundTwice)?;
    let reserved = Bound {
        names: spelled.into_iter().collect(),
        sides_differ: first.sides_differ,
    };
    // FCS checks some nested patterns in separate matches with their own
    // sets of names. Using one set here also rejects `fun x (Some x) -> x`
    // and `fun ((x | x), x) -> x` (#1445).
    Bound::refusal(rest.iter().try_fold(reserved, |names, group| {
        disjoint_union(names, collect_disjoint_bindings(*group, Counted::Bound)?)
    }))
}

/// Could FCS generate this parameter name?
fn is_generated_param_name(name: &str) -> bool {
    ["_arg", "unitVar"].iter().any(|prefix| {
        name.strip_prefix(prefix)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// One or more parameter patterns for a function or lambda.
/// For example, `fun x (y, z) -> x + y + z` has two parameters,
/// `x` and `(y, z)`.
///
/// The [pattern rules](LinearPat) apply across all parameters.
/// For example, `fun x y -> x` is fine, but `fun x x -> x` binds `x` twice.
/// The check also rejects some forms F# accepts, such as `fun x (Some x) -> x`.
/// Use distinct names and avoid names like `_arg1` and `unitVar2` that
/// the compiler might generate for a parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Params<V: Version>(Vec1<Pat<V>>);

impl<V: Version> Params<V> {
    /// Checks all parameter patterns together. On failure, returns the
    /// [reason](PatRefusal) and all the original patterns in order.
    pub fn new(pats: Vec1<Pat<V>>) -> Result<Self, (PatRefusal, Vec1<Pat<V>>)> {
        let each: Vec<&[Pat<V>]> = pats.as_slice().iter().map(std::slice::from_ref).collect();
        match params_refusal(&each) {
            Ok(()) => Ok(Params(pats)),
            Err(why) => Err((why, pats)),
        }
    }

    /// Borrows the parameter patterns in source order.
    pub fn pats(&self) -> &Vec1<Pat<V>> {
        &self.0
    }

    /// Returns the parameter patterns in source order.
    pub fn into_pats(self) -> Vec1<Pat<V>> {
        self.0
    }
}

/// An F# type, as written in a type annotation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    /// A named type, `int`, `System.String` or `global.System.String`.
    Name(EntityRef),
    /// A generic type applied to arguments, `Map<int, string>`.
    App { head: EntityRef, args: Vec1<Type> },
    /// A type variable, `'a`.
    Var(TyparName),
    /// A function type such as `string -> int`.
    Fun { arg: Box<Type>, ret: Box<Type> },
    /// A tuple type such as `string * int`.
    Tuple(Vec2<Type>),
    /// An array type such as `int[]` or `int[,]`.
    Array { rank: ArrayRank, elem: Box<Type> },
    /// The placeholder `_` asks F# to infer this part of the type.
    Anon,
}

impl Type {
    /// Does any part of this type use the placeholder `_`?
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

    /// Appends each occurrence of a type variable to `out` in source order.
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

/// The number of dimensions of an array. For example, `int[]` has
/// rank 1 and `int[,]` has rank 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArrayRank(u8);

impl ArrayRank {
    /// Returns `None` for zero or for more than 32 dimensions, .NET's limit.
    pub fn new(rank: u8) -> Option<Self> {
        (1..=32).contains(&rank).then_some(ArrayRank(rank))
    }

    /// Returns the number of dimensions.
    pub fn get(self) -> u8 {
        self.0
    }
}
