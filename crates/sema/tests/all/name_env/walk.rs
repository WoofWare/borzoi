//! A project's files, walked in the order that F# checks them
//! (`CheckDeclarations.fs`): each declaration joins the tree of its module or
//! namespace and the environment, and each `open` opens what is there to open.
//!
//! What is walked so far is declarations: namespaces, modules, `open`s, module
//! abbreviations, types, exceptions and values. A form that isn't copied yet (see
//! the callers of [`Walk::not_copied`]) leaves a mark in its place, and so does
//! each name that an expression may bind. Signature files aren't read at all, so
//! this is only for projects without any.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use borzoi_assembly::op_name::compile_op_name;
use borzoi_cst::syntax::*;
use borzoi_sema::FcsRange as _;

use super::declared::*;
use super::environment::{Entry, Environment, Table};
use crate::common::name_tables::Place;

/// The environment in which F# looks names up in a stretch of a file.
#[derive(Debug)]
pub struct Site {
    pub range: TextRange,
    pub environment: Environment,
}

pub(super) struct Walk<'a> {
    file: &'a Path,
    pub(super) environment: Environment,
    sites: Vec<Site>,
}

/// What a declaration's attributes say of names.
#[derive(Default)]
pub(super) struct Attributes {
    auto_open: bool,
    require_qualified_access: bool,
    pub(super) literal: bool,
    is_struct: bool,
    measure: bool,
    /// One of them may be any of these by another name.
    pub(super) unknown: bool,
}

/// The type of an attribute.
enum AttributeType {
    /// FSharp.Core's of this name.
    OfCore(Name),
    /// One that says nothing of names: the project's own, or another library's.
    Other,
    NotKnown,
}

impl Attributes {
    /// What FSharp.Core's attribute of this name, in full, says of names, if anything.
    fn flag(&mut self, name: &str) -> Option<&mut bool> {
        Some(match name.strip_suffix("Attribute")? {
            "AutoOpen" => &mut self.auto_open,
            "RequireQualifiedAccess" => &mut self.require_qualified_access,
            "Literal" => &mut self.literal,
            "Struct" => &mut self.is_struct,
            "Measure" => &mut self.measure,
            _ => return None,
        })
    }
}

/// The environments of each file of a project, given in Compile order. A site
/// inside another is the later of the two.
///
/// The first of them starts from `environment`.
pub fn walk_project(files: &[(PathBuf, ImplFile)], mut environment: Environment) -> Vec<Vec<Site>> {
    let mut sites = Vec::new();
    for (path, file) in files {
        let mut walk = Walk {
            file: path,
            environment,
            sites: Vec::new(),
        };
        walk.file(file);
        environment = walk.environment;
        sites.push(walk.sites);
    }
    sites
}

/// A type has members, which aren't followed.
const UNKNOWN_MEMBERS: Mark = Mark {
    cause: Cause::NotCopied,
    hides: Hides::Members,
    name: None,
};

/// The keyword `global` as a name, which a quoted one isn't (`MangledGlobalName`).
pub const GLOBAL: &str = "`global`";

pub(super) fn text(token: &SyntaxToken) -> Name {
    let text = token.text();
    if text == "global" {
        return GLOBAL.into();
    }
    let quoted = text.strip_prefix("``").and_then(|t| t.strip_suffix("``"));
    quoted.unwrap_or(text).into()
}

/// The name of an active pattern's function.
pub(super) fn active_name(pattern: &ActivePatName) -> Name {
    let cases: Vec<Name> = pattern.case_tokens().map(|t| text(&t)).collect();
    format!("|{}|", cases.join("|")).into()
}

pub(super) fn names(path: &LongIdent) -> Vec<Name> {
    path.idents().map(|t| text(&t)).collect()
}

/// Whether the word `private` stands before a name's pattern or in it: in `let
/// (private X) = 1` it is beside the pattern.
fn follows_private(pattern: &SyntaxNode) -> bool {
    let mut own = pattern
        .children_with_tokens()
        .filter_map(|c| c.into_token());
    let before = pattern.first_token().and_then(|t| t.prev_token());
    let before = std::iter::successors(before, |t| t.prev_token());
    let before = { before }.find(|t| !t.kind().is_trivia());
    before.is_some_and(|t| t.text() == "private") || own.any(|t| t.text() == "private")
}

fn is_private(access: Option<SyntaxToken>) -> bool {
    access.is_some_and(|t| t.text() == "private")
}

impl Walk<'_> {
    pub(super) fn place(&self, token: &SyntaxToken) -> Place {
        self.place_at(token.fcs_range())
    }

    fn place_at(&self, range: TextRange) -> Place {
        Place::Project {
            file: self.file.to_owned(),
            start: range.start().into(),
        }
    }

    pub(super) fn site(&mut self, node: &SyntaxNode) {
        let environment = self.environment.clone();
        self.sites.push(Site {
            range: node.text_range(),
            environment,
        });
    }

    fn access(&self, outer: &Access, private: bool) -> Access {
        let here = private.then(|| self.environment.inside.clone());
        outer.iter().cloned().chain(here).collect()
    }

    /// `node` declares something that this walk doesn't follow. It may have added
    /// anything of the name, or of any name where there's none; and in it there's
    /// no telling what anything is.
    fn not_copied(&mut self, into: &Entity, node: &SyntaxNode, name: Option<Name>) {
        let mark = Mark {
            cause: Cause::NotCopied,
            hides: Hides::Anything,
            name,
        };
        into.contents.borrow_mut().marks.push(mark.clone());
        self.unknown_site(node);
        self.environment.add_unknown(mark);
    }

    /// There's no telling what anything is in `node`.
    pub(super) fn unknown_site(&mut self, node: &SyntaxNode) {
        let outside = self.environment.clone();
        self.environment.add_unknown(Mark {
            cause: Cause::NotCopied,
            hides: Hides::Anything,
            name: None,
        });
        self.site(node);
        self.environment = outside;
    }

    // ---- files -------------------------------------------------------------

    /// Each part of the file in turn (`NamespaceFragment`,
    /// CheckDeclarations.fs:5895). Then what all of them declare joins the
    /// environment of the later files (ParseAndCheckInputs.fs:1123).
    fn file(&mut self, file: &ImplFile) {
        let nowhere = self.place_at(TextRange::empty(0.into()));
        let root = || {
            Rc::new(Entity::new(
                &Name::from(""),
                nowhere.clone(),
                Kind::Namespace,
            ))
        };
        let whole = root();
        let before_file = self.environment.clone();
        for part in file.modules() {
            let of_part = root();
            let before_part = self.environment.clone();
            let tokens: Vec<SyntaxToken> = part
                .long_id()
                .iter()
                .flat_map(|l| l.idents().collect::<Vec<_>>())
                .collect();
            let mut path: Vec<(Name, Place)> = tokens
                .iter()
                .map(|t| (text(t), self.place(t)))
                .filter(|(n, _)| &**n != GLOBAL)
                .collect();
            let module = match part.kind() {
                // It has to be the last, so nothing names it.
                ModuleOrNamespaceKind::Anon => Some(("(the file)".into(), nowhere.clone())),
                ModuleOrNamespaceKind::NamedModule => path.pop(),
                _ => None,
            };
            let is_module = module.is_some();
            self.environment.inside = path.iter().map(|(n, _)| n.clone()).collect();
            let before_own = self.environment.clone();
            if !path.is_empty() {
                // Only the whole path is opened, and not what encloses it
                // (`ImplicitlyOpenOwnNamespace`, 362).
                let own: Vec<Name> = self.environment.inside.to_vec();
                let found = self.environment.modules_at(&own);
                self.environment.open(&found);
            }
            self.site(part.syntax());
            if let Some(path) = part.long_id() {
                let environment = before_own;
                self.sites.push(Site {
                    range: path.syntax().text_range(),
                    environment,
                });
            }
            let attributes = self.attributes(part.attributes());
            let mut inner = of_part.clone();
            for (name, place) in &path {
                let namespace = Rc::new(Entity::new(name, place.clone(), Kind::Namespace));
                inner.contents.borrow_mut().entities.push(namespace.clone());
                inner = namespace;
            }
            if part.is_rec() || attributes.unknown {
                self.not_copied(&of_part, part.syntax(), None);
            } else if let Some((name, place)) = module {
                let access = self.access(&Rc::from([]), is_private(part.access()));
                let module = Rc::new(Entity {
                    access,
                    auto_open: attributes.auto_open,
                    require_qualified_access: attributes.require_qualified_access,
                    ..Entity::new(&name, place, Kind::Module)
                });
                self.environment.enter(&name);
                self.declarations(&module, part.decls());
                inner.contents.borrow_mut().entities.push(module);
            } else {
                self.declarations(&inner, part.decls());
            }
            // What a `namespace global` opened stays for the file's next part.
            self.environment.inside = Rc::from([]);
            if !path.is_empty() || is_module {
                self.environment = before_part;
                self.environment.add_root(&of_part);
            }
            whole.take_in(&of_part);
        }
        self.environment = before_file;
        self.environment.add_root(&whole);
    }

    // ---- declarations ---------------------------------------------------------

    /// `TcModuleOrNamespaceElementsNonMutRec`, CheckDeclarations.fs:5976.
    fn declarations(&mut self, into: &Rc<Entity>, declarations: impl Iterator<Item = ModuleDecl>) {
        for declaration in declarations {
            // Its attributes; the parts with another environment follow.
            self.site(declaration.syntax());
            match declaration {
                ModuleDecl::Open(open) => self.open(&open),
                ModuleDecl::ModuleAbbrev(short) => self.module_abbreviation(into, &short),
                ModuleDecl::Types(group) => self.types(into, &group),
                ModuleDecl::Exception(exception) => self.exception(into, &exception),
                ModuleDecl::NestedModule(module) => self.module(into, &module),
                ModuleDecl::Let(bindings) => self.values(into, &bindings),
                ModuleDecl::Extern(function) => self.not_copied(into, function.syntax(), None),
                ModuleDecl::Expr(expression) => {
                    self.expression(expression.syntax());
                }
                ModuleDecl::Attributes(_) | ModuleDecl::HashDirective(_) => {}
            }
        }
    }

    fn open(&mut self, open: &OpenDecl) {
        match open.long_ident() {
            Some(path) if !open.is_type() => {
                let found = self.environment.modules_at(&names(&path));
                self.environment.open(&found);
            }
            // `open type`. It declares nothing in its module.
            _ => self.environment.add_unknown(Mark {
                cause: Cause::NotCopied,
                hides: Hides::Anything,
                name: None,
            }),
        }
    }

    /// `module N = A.B`. It may stand for several modules, but not for a
    /// namespace, and is no declaration of the module it's in.
    fn module_abbreviation(&mut self, into: &Entity, short: &ModuleAbbrevDecl) {
        let (Some(ident), Some(path)) = (short.ident(), short.long_id()) else {
            return self.not_copied(into, short.syntax(), None);
        };
        let Some(name) = names(&ident).pop() else {
            return self.not_copied(into, short.syntax(), None);
        };
        let (mut modules, mark) = self.environment.modules_at(&names(&path));
        modules.retain(|m| matches!(*m.kind.borrow(), Kind::Module));
        if let Some(mark) = mark {
            self.environment.add_unknown(Mark {
                name: Some(name.clone()),
                ..mark
            });
        }
        if !modules.is_empty() {
            self.environment.add_module_abbreviation(&name, modules);
        }
        // F# reports its name as a use, with the name in scope.
        self.site(ident.syntax());
    }

    fn module(&mut self, into: &Rc<Entity>, module: &NestedModuleDecl) {
        let attributes = self.attributes(module.attributes());
        let Some(token) = module.long_id().and_then(|l| l.idents().next()) else {
            return self.not_copied(into, module.syntax(), None);
        };
        let name = text(&token);
        if into.inside(&name).is_some() {
            // F# reports the second of one name, and leaves it out.
            return self.not_copied(into, module.syntax(), None);
        }
        if module.is_rec() || attributes.unknown {
            // If it opens itself it may add any name.
            let opens = attributes.auto_open || attributes.unknown;
            return self.not_copied(into, module.syntax(), (!opens).then_some(name));
        }
        let entity = Rc::new(Entity {
            access: self.access(&into.access, is_private(module.access())),
            auto_open: attributes.auto_open,
            require_qualified_access: attributes.require_qualified_access,
            ..Entity::new(&name, self.place(&token), Kind::Module)
        });
        let outside = self.environment.clone();
        self.environment.enter(&name);
        self.declarations(&entity, module.decls());
        self.environment = outside;
        into.contents.borrow_mut().entities.push(entity.clone());
        self.environment.add_module(&entity);
    }

    fn exception(&mut self, into: &Rc<Entity>, exception: &ExceptionDefnDecl) {
        let Some(token) = exception.union_case().and_then(|c| c.ident()) else {
            return self.not_copied(into, exception.syntax(), None);
        };
        if exception.abbrev_path().is_some() {
            return self.not_copied(into, exception.syntax(), Some(text(&token)));
        }
        let attributes = self.attributes(exception.attributes());
        if attributes.auto_open || attributes.unknown {
            // It opens its static members.
            return self.not_copied(into, exception.syntax(), None);
        }
        let mut other_fields = Vec::new();
        for (i, field) in exception
            .union_case()
            .iter()
            .flat_map(|c| c.fields())
            .enumerate()
        {
            // F# numbers one without a name.
            other_fields.push(match field.ident() {
                Some(token) => Named {
                    name: text(&token),
                    place: self.place(&token),
                },
                None => Named {
                    name: format!("Data{i}").into(),
                    place: self.place_at(field.syntax().text_range()),
                },
            });
        }
        let twice = |e: &Rc<Entity>| !e.is_module_or_namespace() && e.name == text(&token);
        if into.contents.borrow().entities.iter().any(twice) {
            return self.not_copied(into, exception.syntax(), None);
        }
        let entity = Rc::new(Entity {
            access: self.access(&into.access, is_private(exception.access())),
            other_fields,
            ..Entity::new(&text(&token), self.place(&token), Kind::Exception)
        });
        if exception.members().next().is_some() {
            entity.contents.borrow_mut().marks.push(UNKNOWN_MEMBERS);
        }
        into.contents.borrow_mut().entities.push(entity.clone());
        self.environment.add_type(&entity);
        for member in exception.members() {
            self.unknown_site(member.syntax());
        }
    }

    // ---- values ---------------------------------------------------------------

    fn values(&mut self, into: &Rc<Entity>, declaration: &LetDecl) {
        if matches!(*into.kind.borrow(), Kind::Namespace) {
            // A namespace has no values, which F# reports.
            return self.unknown_site(declaration.syntax());
        }
        let in_parentheses = |b: Binding| matches!(b.pat(), Some(Pat::Paren(_)));
        if declaration.is_rec() && declaration.bindings().any(in_parentheses) {
            // `let rec (f: int -> int) = ...`: F# reports it, and goes on without any
            // of the group (`AnalyzeRecursiveDecl`, CheckExpressions.fs).
            for binding in declaration.bindings() {
                self.binding(&binding, None, true);
            }
            return;
        }
        let before_all = self.attributes(declaration.attributes());
        let mut values = Vec::new();
        for (i, binding) in declaration.bindings().enumerate() {
            let own = self.attributes(binding.attributes());
            let literal = own.literal || i == 0 && before_all.literal;
            if own.unknown || before_all.unknown {
                return self.not_copied(into, declaration.syntax(), None);
            }
            let Some(head) = self.value(&into.access, &binding, literal) else {
                return self.not_copied(into, declaration.syntax(), None);
            };
            values.push((head.0.clone().map(Rc::new), binding, head));
        }
        if declaration.is_rec() {
            // Attributes and types are read before the names are there, and some
            // of them again after.
            self.unknown_site(declaration.syntax());
            // The first is added last, and it stays so (`AddLocalVals` folds back).
            for value in values
                .iter()
                .rev()
                .filter_map(|(value, _, _)| value.as_ref())
            {
                self.environment.add_value(value);
            }
        }
        for (_, binding, head) in &values {
            self.binding(binding, Some(head), declaration.is_rec());
        }
        for value in values.into_iter().filter_map(|(value, _, _)| value) {
            into.contents.borrow_mut().values.push(value.clone());
            if !declaration.is_rec() {
                self.environment.add_value(&value);
            }
        }
    }

    /// The value of a binding that declares one name, or none for one that
    /// declares nothing, and the part of its pattern that says so. `None` for a
    /// pattern that isn't followed.
    pub(super) fn value(
        &self,
        outer: &Access,
        binding: &Binding,
        literal: bool,
    ) -> Option<(Option<Value>, SyntaxNode)> {
        let mut pattern = binding.pat()?;
        let mut in_parentheses = false;
        loop {
            pattern = match &pattern {
                Pat::Typed(typed) => typed.pat()?,
                Pat::Paren(inner) => {
                    in_parentheses = true;
                    inner.inner()?
                }
                _ => break,
            };
        }
        // One in parentheses is a pattern like any other: `(X)` may be a case, and
        // `(X a)` is no function.
        if in_parentheses && let Pat::LongIdent(path) = &pattern {
            let alone = path.args().next().is_none() && path.name_pat_pairs().is_none();
            let token = path
                .head()
                .into_iter()
                .flat_map(|h| h.idents().next())
                .next()?;
            let entries = self.environment.entries(Table::Pattern, &text(&token));
            if !alone || !entries.known.is_empty() || entries.mark.is_some() {
                return None;
            }
        }
        let head = pattern.syntax().clone();
        let (name, active) = match &pattern {
            Pat::Wildcard(_) | Pat::Const(_) => return Some((None, head)),
            Pat::Named(named) => (named.ident(), named.active_pat_name()),
            Pat::LongIdent(applied) => {
                let mut names = applied
                    .head()
                    .into_iter()
                    .flat_map(|h| h.idents().collect::<Vec<_>>());
                (
                    names.next().filter(|_| names.next().is_none()),
                    applied.active_pat_name(),
                )
            }
            _ => return None,
        };
        let private = is_private(binding.access()) || follows_private(pattern.syntax());
        let access = self.access(outer, private);
        if let Some(active) = active {
            return Some((Some(self.active(access, &active)?), head));
        }
        let token = name?;
        let value = Value {
            name: compile_op_name(&text(&token)).into(),
            place: self.place(&token),
            access,
            literal,
            cases: Vec::new(),
        };
        Some((Some(value), head))
    }

    pub(super) fn active(&self, access: Access, pattern: &ActivePatName) -> Option<Value> {
        let cases = pattern.case_tokens().map(|t| text(&t));
        Some(Value {
            name: active_name(pattern),
            place: self.place_at(pattern.name_range()?),
            access,
            literal: false,
            cases: cases.filter(|case| &**case != "_").collect(),
        })
    }

    // ---- types ------------------------------------------------------------------

    /// `type ... and ...` (`TcMutRecDefns_Phase1`, 4342).
    fn types(&mut self, into: &Rc<Entity>, declaration: &TypeDefnsDecl) {
        let definitions: Vec<TypeDefn> = declaration.defns().collect();
        let mut group = Vec::new();
        let mut extensions = Vec::new();
        for definition in &definitions {
            let name = definition.long_id().and_then(|l| names(&l).pop());
            let names_attribute = |name: &Name| {
                let mut uses = definitions
                    .iter()
                    .flat_map(|d| d.attributes().collect::<Vec<_>>());
                let short = |name: &str| name.strip_suffix("Attribute").unwrap_or(name).to_owned();
                uses.any(|l| {
                    l.attributes()
                        .filter_map(|a| a.type_name())
                        .any(|p| names(&p).last().is_some_and(|n| short(n) == short(name)))
                })
            };
            if name.as_ref().is_some_and(names_attribute) {
                // An attribute in the group may be that type.
                return self.not_copied(into, declaration.syntax(), None);
            }
            let is_augmentation = matches!(
                definition.repr(),
                Some(TypeDefnRepr::ObjectModel(o)) if o.is_augmentation()
            );
            if is_augmentation {
                // It adds no name to these tables.
                extensions.push(definition);
                self.unknown_site(definition.syntax());
                continue;
            }
            match self.type_entity(into, definition) {
                Some(entity) => group.push((entity, definition)),
                // `[<Measure>] type m`, or an error.
                None if definition.repr().is_none() && definitions.len() == 1 => {
                    return self.not_copied(into, declaration.syntax(), name);
                }
                None => return self.not_copied(into, declaration.syntax(), None),
            }
        }
        let mut names: HashSet<(Name, usize)> = HashSet::new();
        for entity in into
            .contents
            .borrow()
            .entities
            .iter()
            .filter(|e| !e.is_module_or_namespace())
        {
            names.insert((entity.name.clone(), entity.arity));
        }
        if !group
            .iter()
            .all(|(e, _)| names.insert((e.name.clone(), e.arity)))
        {
            // F# reports the second of one name, and leaves out what's with it.
            return self.not_copied(into, declaration.syntax(), None);
        }
        let is_struct = |d: &TypeDefn| self.attributes(d.attributes()).is_struct;
        let is_struct: Vec<bool> = group.iter().map(|(_, d)| is_struct(d)).collect();
        let outside = self.environment.clone();
        // What each abbreviation stands for is told with the group in scope.
        for (entity, _) in &group {
            self.environment.add_type(entity);
        }
        let mut marks = Vec::new();
        for ((entity, definition), is_struct) in group.iter().zip(is_struct) {
            if let Some(TypeDefnRepr::Abbrev(abbreviation)) = definition.repr() {
                marks.extend(self.settle(entity, &abbreviation, is_struct));
            }
        }
        // While the definitions and their attributes are checked there are only the
        // types' names.
        self.environment = outside.clone();
        for (entity, _) in &group {
            self.environment.add_type_name(entity);
        }
        for (_, definition) in &group {
            self.site(definition.syntax());
        }
        // Its members have the types in full, and names of their own.
        self.environment.add_unknown(Mark {
            cause: Cause::NotCopied,
            hides: Hides::Anything,
            name: None,
        });
        for (_, definition) in &group {
            for member in definition.members() {
                self.site(member.syntax());
            }
            if let Some(TypeDefnRepr::ObjectModel(object)) = definition.repr() {
                for member in object.members() {
                    self.site(member.syntax());
                }
            }
            if let Some(constructor) = definition.implicit_ctor() {
                self.site(constructor.syntax());
            }
        }
        self.environment = outside;
        for (_, definition) in &group {
            // Its type parameters are read before its name is there, but not what
            // constrains them.
            if let Some(parameters) = definition.typar_decls() {
                let plain = |p: TyparDecl| p.attributes().next().is_none();
                if parameters.constraint_clause().is_none() && parameters.typars().all(plain) {
                    self.site(parameters.syntax());
                } else {
                    self.unknown_site(parameters.syntax());
                }
            }
        }
        let mut contents = into.contents.borrow_mut();
        for (entity, _) in &group {
            contents.entities.push(entity.clone());
            self.environment.add_type(entity);
        }
        marks.extend((!extensions.is_empty()).then_some(UNKNOWN_MEMBERS));
        for definition in &definitions {
            marks.extend(patterns_within(definition));
        }
        for mark in marks {
            contents.marks.push(mark.clone());
            self.environment.add_unknown(mark);
        }
        drop(contents);
        for extension in extensions {
            self.extend(extension);
        }
    }

    /// `type X with ...`: the members are `X`'s own if it's of the same module, and
    /// an extension's otherwise. Which it is isn't told here, so whatever `X` may be
    /// has members that aren't known.
    fn extend(&self, extension: &TypeDefn) {
        let path = extension.long_id().map(|l| names(&l)).unwrap_or_default();
        let Some((name, on)) = path.split_last() else {
            return;
        };
        let mut types: Vec<Rc<Entity>> = Vec::new();
        for entry in self.environment.entries(Table::Types, name).known {
            types.extend(match entry {
                Entry::Entity(entity) => Some(entity),
                _ => None,
            });
        }
        for module in self.environment.modules_at(on).0 {
            types.extend(module.contents.borrow().entities.iter().cloned());
        }
        for of in types.iter().filter(|e| e.name == *name) {
            let of = of.abbreviated().unwrap_or_else(|_| of.clone());
            of.contents.borrow_mut().marks.push(UNKNOWN_MEMBERS);
        }
    }

    /// The entity of a type's definition; an abbreviation's is settled later.
    fn type_entity(&mut self, into: &Entity, definition: &TypeDefn) -> Option<Rc<Entity>> {
        let attributes = self.attributes(definition.attributes());
        let representation = definition.repr()?;
        let mut path = definition
            .long_id()?
            .idents()
            .collect::<Vec<_>>()
            .into_iter();
        let token = path.next().filter(|_| path.next().is_none())?;
        // `[<AutoOpen>]` on a type opens its static members.
        if attributes.unknown || attributes.measure || attributes.auto_open {
            return None;
        }
        // Measures don't count, but for an abbreviation's (`ComputeTyconName`, 2592).
        let mut arity = 0;
        for parameter in definition.typar_decls().iter().flat_map(|t| t.typars()) {
            let says = self.attributes(parameter.attributes());
            if says.unknown {
                return None;
            }
            let is_abbreviation = matches!(representation, TypeDefnRepr::Abbrev(_));
            arity += usize::from(is_abbreviation || !says.measure);
        }
        let of_struct = |is_struct| {
            if is_struct {
                Kind::Constructed
            } else {
                Kind::Plain
            }
        };
        let mut cases = Vec::new();
        let mut labels = Vec::new();
        let mut other_fields = Vec::new();
        let mut private = false;
        let mut constructor = Some(false);
        let named = |token: SyntaxToken| Named {
            name: text(&token),
            place: self.place(&token),
        };
        let kind = match &representation {
            TypeDefnRepr::Union(union) => {
                cases.extend(union.cases().filter_map(|c| c.ident()).map(named));
                private = is_private(union.access());
                of_struct(attributes.is_struct)
            }
            TypeDefnRepr::Record(record) => {
                if record.items().count() != record.fields().count() {
                    // `{ ...Other }` takes the other's labels.
                    return None;
                }
                labels.extend(record.fields().filter_map(|f| f.ident()).map(named));
                private = is_private(record.access());
                of_struct(attributes.is_struct)
            }
            TypeDefnRepr::Enum(cases) => {
                other_fields.extend(cases.cases().filter_map(|c| c.ident()).map(named));
                constructor = Some(true);
                Kind::Constructed
            }
            TypeDefnRepr::Delegate(_) => {
                constructor = Some(true);
                Kind::Constructed
            }
            TypeDefnRepr::Abbrev(_) => Kind::AbbreviatesNoClass,
            TypeDefnRepr::ObjectModel(object) if object.is_struct() || object.is_class() => {
                let none = object.members().next().is_none();
                let known = object.is_struct() || definition.implicit_ctor().is_some();
                // Without those it may have a `new` among its members.
                constructor = (known || none).then_some(known);
                Kind::Constructed
            }
            TypeDefnRepr::ObjectModel(object) if object.is_interface() => {
                constructor = Some(true);
                Kind::Plain
            }
            // One that says neither is told by its members (`InferTyconKind`,
            // 2613): with a constructor it's a class.
            TypeDefnRepr::ObjectModel(_) if definition.implicit_ctor().is_some() => {
                constructor = Some(true);
                Kind::Constructed
            }
            TypeDefnRepr::ObjectModel(_) | TypeDefnRepr::InlineIl(_) => return None,
        };
        let of_object = match &representation {
            TypeDefnRepr::ObjectModel(object) => object.members().next(),
            _ => None,
        };
        let mut contents = Contents::default();
        if of_object.or_else(|| definition.members().next()).is_some() {
            contents.marks.push(UNKNOWN_MEMBERS);
        }
        let access = self.access(&into.access, is_private(definition.access()));
        Some(Rc::new(Entity {
            arity,
            inner_access: self.access(&access, private),
            access,
            constructor,
            require_qualified_access: attributes.require_qualified_access,
            cases: cases.into(),
            labels,
            other_fields,
            contents: contents.into(),
            ..Entity::new(&text(&token), self.place(&token), kind)
        }))
    }

    /// `type W = X`: another name for `X`, or a union with the one case `X`
    /// where there's no such type, or that is `W` itself
    /// (`TyconCoreAbbrevThatIsReallyAUnion`, 2637).
    fn settle(
        &mut self,
        entity: &Rc<Entity>,
        abbreviation: &TypeAbbrev,
        is_struct: bool,
    ) -> Option<Mark> {
        let mut target = abbreviation.ty();
        while let Some(Type::Paren(inner)) = &target {
            target = inner.inner();
        }
        let (path, arity) = match &target {
            Some(Type::LongIdent(name)) => (name.long_ident(), 0),
            Some(Type::App(applied)) => match applied.type_name() {
                Some(Type::LongIdent(name)) => (name.long_ident(), applied.type_args().len()),
                _ => (None, 0),
            },
            Some(Type::Fun(_)) => return None,
            Some(Type::Tuple(tuple)) => {
                let is_struct = tuple.is_struct();
                *entity.kind.borrow_mut() = Kind::AbbreviatesTuple { is_struct };
                return None;
            }
            _ => (None, 0),
        };
        let token = path.as_ref().and_then(|p| p.idents().next());
        let path = path.map(|p| names(&p)).unwrap_or_default();
        let [name] = path.as_slice() else {
            // A path, or a form of type that isn't followed.
            let mark = Mark {
                cause: Cause::NotCopied,
                hides: Hides::Constructor,
                name: Some(entity.name.clone()),
            };
            *entity.kind.borrow_mut() = Kind::AbbreviatesUnknown(mark);
            return None;
        };
        let types = self.environment.entries(Table::Types, name);
        let entity_of = |e: &Entry| {
            if let Entry::Entity(e) = e {
                Some(e.clone())
            } else {
                None
            }
        };
        let known: Vec<Rc<Entity>> = types.known.iter().filter_map(entity_of).collect();
        // The newest with that number of parameters, or else the newest.
        let of_arity = known.iter().find(|e| e.arity == arity);
        let found = of_arity.or(known.first().filter(|_| types.mark.is_none()));
        if of_arity.is_none() && found.is_some() {
            // F# rejects it, and what it makes of it isn't followed.
            let mark = Mark {
                cause: Cause::NotCopied,
                hides: Hides::Constructor,
                name: Some(entity.name.clone()),
            };
            *entity.kind.borrow_mut() = Kind::AbbreviatesUnknown(mark);
            return None;
        }
        let may_be_a_case = matches!(target, Some(Type::LongIdent(_)));
        // F# compares the type's own name with the number of its parameters.
        let of_itself = may_be_a_case && *name == entity.name && entity.arity == 0;
        let kind = match (found, types.mark) {
            (Some(found), _) if !of_itself && !found.stands_for(entity) => {
                Kind::Abbreviation(found.clone())
            }
            (_, mark) if may_be_a_case && (of_itself || mark.is_none()) => {
                entity.cases.borrow_mut().push(Named {
                    name: name.clone(),
                    place: self.place(&token.expect("one name has a token")),
                });
                if is_struct {
                    Kind::Constructed
                } else {
                    Kind::Plain
                }
            }
            (_, mark) => {
                let cause = mark.map_or(Cause::NotCopied, |m| m.cause);
                let hides = |hides, name: &Name| Mark {
                    cause,
                    hides,
                    name: Some(name.clone()),
                };
                *entity.kind.borrow_mut() =
                    Kind::AbbreviatesUnknown(hides(Hides::Constructor, &entity.name));
                return may_be_a_case.then(|| hides(Hides::Items, name));
            }
        };
        *entity.kind.borrow_mut() = kind;
        None
    }

    // ---- attributes ---------------------------------------------------------------

    /// What a declaration's attributes say. F# goes by the types that they are.
    pub(super) fn attributes(&self, lists: impl Iterator<Item = AttributeList>) -> Attributes {
        let mut out = Attributes::default();
        for attribute in lists.flat_map(|l| l.attributes().collect::<Vec<_>>()) {
            let path = attribute.type_name().map(|p| names(&p)).unwrap_or_default();
            let name = match self.attribute_type(&path) {
                AttributeType::NotKnown => {
                    out.unknown = true;
                    continue;
                }
                AttributeType::OfCore(name) => name,
                AttributeType::Other => continue,
            };
            if let Some(flag) = out.flag(&name) {
                *flag = true;
            }
        }
        out
    }

    /// F# looks an attribute's type up like any other, `XAttribute` before `X`.
    fn attribute_type(&self, path: &[Name]) -> AttributeType {
        let Some((name, on)) = path.split_last() else {
            return AttributeType::Other;
        };
        let is = |found: &Rc<Entity>| match &found.place {
            // It may be another name for one of FSharp.Core's.
            _ if found.is_abbreviation() => AttributeType::NotKnown,
            Place::Referenced { assembly, .. } if assembly == "FSharp.Core" => {
                AttributeType::OfCore(found.name.clone())
            }
            _ => AttributeType::Other,
        };
        // That no library was read isn't told here.
        let is_known = |mark: &Mark| mark.cause != Cause::Library;
        let (modules, mark) = match on {
            [] => (Vec::new(), None),
            on => self.environment.modules_at(on),
        };
        for candidate in [format!("{name}Attribute"), name.to_string()].map(Name::from) {
            if on.is_empty() {
                let types = self.environment.entries(Table::Types, &candidate);
                if let Some(Entry::Entity(found)) = types.known.first() {
                    return is(found);
                }
                if types.mark.is_some_and(|m| is_known(&m)) {
                    return AttributeType::NotKnown;
                }
            }
            for module in &modules {
                let contents = module.contents.borrow();
                let hides = |m: &Mark| m.may_hide(&candidate, Hides::Anything);
                if contents.marks.iter().any(hides) {
                    return AttributeType::NotKnown;
                }
                let is_it = |e: &&Rc<Entity>| !e.is_module_or_namespace() && e.name == candidate;
                if let Some(found) = contents.entities.iter().rev().find(is_it) {
                    return is(found);
                }
            }
            if mark.as_ref().is_some_and(is_known) {
                return AttributeType::NotKnown;
            }
            // Where no library was read, FSharp.Core's is there all the same, before
            // any type by the short name.
            if Attributes::default().flag(&candidate).is_some() {
                return AttributeType::OfCore(candidate);
            }
        }
        AttributeType::Other
    }
}

/// What the active patterns that a class binds for itself hide in the module that
/// it's in. F# has their cases there if a member of the class uses them, as each is
/// then a member too (`AddValRefsToActivePatternsNameEnv`).
fn patterns_within(definition: &TypeDefn) -> Vec<Mark> {
    let names = definition.syntax().descendants();
    let names = names.filter_map(ActivePatName::cast);
    let cases = names.flat_map(|n| n.case_tokens().collect::<Vec<_>>());
    let mark = |case: SyntaxToken| Mark {
        cause: Cause::NotCopied,
        hides: Hides::Items,
        name: Some(text(&case)),
    };
    cases.map(mark).collect()
}
