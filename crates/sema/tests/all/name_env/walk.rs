//! A project's files, walked in the order that F# checks them
//! (`CheckDeclarations.fs`): each declaration joins the tree of its module or
//! namespace and the environment, and each `open` opens what is there to open.
//!
//! What is walked so far is declarations: namespaces, modules, `open`s, module
//! abbreviations, types, exceptions and values. A form that isn't copied yet
//! (listed at [`Walk::not_copied`]'s callers) leaves a mark in its place.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use borzoi_cst::syntax::*;
use borzoi_sema::FcsRange as _;

use super::declared::*;
use super::environment::{Entry, Environment, Table};
use crate::common::name_tables::Place;

/// The environment in which F# looks names up in a stretch of a file, but for
/// what is bound inside an expression or a member there (a parameter, a local
/// `let`), which this doesn't follow.
#[derive(Debug)]
pub struct Site {
    pub range: TextRange,
    pub environment: Environment,
}

struct Walk<'a> {
    file: &'a Path,
    environment: Environment,
    sites: Vec<Site>,
}

/// What a declaration's attributes say of names.
#[derive(Default)]
struct Attributes {
    auto_open: bool,
    require_qualified_access: bool,
    literal: bool,
    is_struct: bool,
    measure: bool,
    /// The project has a type of one of the names that this reads, so which
    /// attribute it is isn't known here.
    unknown: bool,
}

impl Attributes {
    /// What an attribute of this name says, if it says anything of names.
    fn flag(&mut self, name: &str) -> Option<&mut bool> {
        Some(match name.strip_suffix("Attribute").unwrap_or(name) {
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
/// `in_no_library` are names that no reference declares.
pub fn walk_project(files: &[(PathBuf, ImplFile)], in_no_library: &[&str]) -> Vec<Vec<Site>> {
    let names = in_no_library.iter().map(|n| Name::from(*n));
    let mut environment = Environment::new(names);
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

fn text(token: &SyntaxToken) -> Name {
    let text = token.text();
    let quoted = text.strip_prefix("``").and_then(|t| t.strip_suffix("``"));
    quoted.unwrap_or(text).into()
}

fn names(path: &LongIdent) -> Vec<Name> {
    path.idents().map(|t| text(&t)).collect()
}

fn is_private(access: Option<SyntaxToken>) -> bool {
    access.is_some_and(|t| t.text() == "private")
}

impl Walk<'_> {
    fn place(&self, token: &SyntaxToken) -> Place {
        self.place_at(token.fcs_range())
    }

    fn place_at(&self, range: TextRange) -> Place {
        Place::Project {
            file: self.file.to_owned(),
            start: range.start().into(),
        }
    }

    fn site(&mut self, node: &SyntaxNode) {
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
        let outside = self.environment.clone();
        self.environment.add_unknown(Mark {
            name: None,
            ..mark.clone()
        });
        self.site(node);
        self.environment = outside;
        self.environment.add_unknown(mark);
    }

    // ---- files -------------------------------------------------------------

    /// Each part of the file in turn (`NamespaceFragment`,
    /// CheckDeclarations.fs:5903). Then what all of them declare joins the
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
                .filter(|(n, _)| &**n != "global")
                .collect();
            let module = match part.kind() {
                ModuleOrNamespaceKind::Anon => Some((self.implicit_name(), nowhere.clone())),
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

    /// The name of the module that a file without one is.
    fn implicit_name(&self) -> Name {
        let stem = self
            .file
            .file_stem()
            .expect("a file has a name")
            .to_string_lossy();
        let mut chars = stem.chars();
        let first = chars.next().into_iter().flat_map(char::to_uppercase);
        first.chain(chars).collect::<String>().into()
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
                ModuleDecl::Expr(_) | ModuleDecl::Attributes(_) | ModuleDecl::HashDirective(_) => {}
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
        let entity = Rc::new(Entity {
            access: self.access(&into.access, is_private(exception.access())),
            ..Entity::new(&text(&token), self.place(&token), Kind::Exception)
        });
        into.contents.borrow_mut().entities.push(entity.clone());
        self.environment.add_type(&entity);
    }

    // ---- values ---------------------------------------------------------------

    fn values(&mut self, into: &Rc<Entity>, declaration: &LetDecl) {
        let before_all = self.attributes(declaration.attributes());
        let mut values = Vec::new();
        for (i, binding) in declaration.bindings().enumerate() {
            let own = self.attributes(binding.attributes());
            let literal = own.literal || i == 0 && before_all.literal;
            if own.unknown || before_all.unknown {
                return self.not_copied(into, declaration.syntax(), None);
            }
            let Some(value) = self.value(into, &binding, literal) else {
                return self.not_copied(into, declaration.syntax(), None);
            };
            values.push((Rc::new(value), binding));
        }
        let outside = self.environment.clone();
        if declaration.is_rec() {
            // The first is added last (`AddLocalVals` folds back).
            for (value, _) in values.iter().rev() {
                self.environment.add_value(value);
            }
        }
        let around = self.environment.clone();
        for (value, binding) in &values {
            if !value.cases.is_empty() {
                self.environment.add_active_pattern_results(&value.cases);
            }
            self.site(binding.syntax());
            self.environment = around.clone();
        }
        self.environment = outside;
        for (value, _) in values {
            into.contents.borrow_mut().values.push(value.clone());
            self.environment.add_value(&value);
        }
    }

    /// The value of a binding that declares one name, or `None` for a pattern.
    fn value(&self, into: &Entity, binding: &Binding, literal: bool) -> Option<Value> {
        let mut pattern = binding.pat()?;
        while let Pat::Typed(typed) = &pattern {
            pattern = typed.pat()?;
        }
        let (name, active) = match &pattern {
            Pat::Named(named) => (named.ident(), named.active_pat_name()),
            Pat::LongIdent(applied) => {
                let mut head = applied
                    .head()
                    .into_iter()
                    .flat_map(|h| h.idents().collect::<Vec<_>>());
                (
                    head.next().filter(|_| head.next().is_none()),
                    applied.active_pat_name(),
                )
            }
            _ => return None,
        };
        let access = {
            let mut tokens = pattern
                .syntax()
                .children_with_tokens()
                .filter_map(|c| c.into_token());
            let private = is_private(binding.access()) || tokens.any(|t| t.text() == "private");
            self.access(&into.access, private)
        };
        if let Some(active) = active {
            let range = active.name_range()?;
            let cases: Vec<Name> = active
                .case_tokens()
                .map(|t| text(&t))
                .filter(|n| &**n != "_")
                .collect();
            return Some(Value {
                name: format!("|{}|", cases.join("|")).into(),
                place: self.place_at(range),
                access,
                literal: false,
                cases,
            });
        }
        let token = name?;
        Some(Value {
            name: text(&token),
            place: self.place(&token),
            access,
            literal,
            cases: Vec::new(),
        })
    }

    // ---- types ------------------------------------------------------------------

    /// `type ... and ...` (`TcMutRecDefns_Phase1`, 4300).
    fn types(&mut self, into: &Rc<Entity>, declaration: &TypeDefnsDecl) {
        let definitions: Vec<TypeDefn> = declaration.defns().collect();
        let mut group = Vec::new();
        let mut extensions = false;
        let named = |d: &TypeDefn| d.long_id().and_then(|l| names(&l).pop());
        if definitions
            .iter()
            .filter_map(named)
            .any(|n| Attributes::default().flag(&n).is_some())
        {
            // An attribute in the group may be that type.
            return self.not_copied(into, declaration.syntax(), None);
        }
        for definition in &definitions {
            match self.type_entity(into, definition) {
                Some(entity) => group.push((entity, definition)),
                // An extension adds no name to these tables.
                None if definition.repr().is_none() && definition.members().next().is_some() => {
                    extensions = true;
                }
                // `[<Measure>] type m`, or an error.
                None if definition.repr().is_none() && definitions.len() == 1 => {
                    return self.not_copied(into, declaration.syntax(), named(definition));
                }
                None => return self.not_copied(into, declaration.syntax(), None),
            }
        }
        let outside = self.environment.clone();
        // What each abbreviation stands for is told with the group in scope.
        for (entity, _) in &group {
            self.environment.add_type(entity);
        }
        let mut marks = Vec::new();
        for (entity, definition) in &group {
            if let Some(TypeDefnRepr::Abbrev(abbreviation)) = definition.repr() {
                marks.extend(self.settle(entity, &abbreviation));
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
            // Its type parameters are read before its name is there.
            if let Some(parameters) = definition.typar_decls() {
                self.site(parameters.syntax());
            }
        }
        let mut contents = into.contents.borrow_mut();
        for (entity, _) in &group {
            contents.entities.push(entity.clone());
            self.environment.add_type(entity);
        }
        marks.extend(extensions.then_some(Mark {
            cause: Cause::NotCopied,
            hides: Hides::Members,
            name: None,
        }));
        for mark in marks {
            contents.marks.push(mark.clone());
            self.environment.add_unknown(mark);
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
        if attributes.unknown
            || attributes.measure
            || attributes.auto_open
            || matches!(&representation, TypeDefnRepr::ObjectModel(o) if o.is_augmentation())
        {
            return None;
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
        let mut enum_cases = Vec::new();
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
                enum_cases.extend(cases.cases().filter_map(|c| c.ident()).map(named));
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
            // 2608): with a constructor it's a class.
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
            contents.marks.push(Mark {
                cause: Cause::NotCopied,
                hides: Hides::Members,
                name: None,
            });
        }
        let access = self.access(&into.access, is_private(definition.access()));
        Some(Rc::new(Entity {
            arity: definition.typar_decls().map_or(0, |t| t.typars().count()),
            inner_access: self.access(&access, private),
            access,
            constructor,
            require_qualified_access: attributes.require_qualified_access,
            cases: cases.into(),
            labels,
            enum_cases,
            contents: contents.into(),
            ..Entity::new(&text(&token), self.place(&token), kind)
        }))
    }

    /// `type W = X`: another name for `X`, or a union with the one case `X`
    /// where there's no such type, or that is `W` itself
    /// (`TyconCoreAbbrevThatIsReallyAUnion`, 2637).
    fn settle(&mut self, entity: &Rc<Entity>, abbreviation: &TypeAbbrev) -> Option<Mark> {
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
                if tuple.is_struct() {
                    *entity.kind.borrow_mut() = Kind::Constructed;
                }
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
        let may_be_a_case = matches!(target, Some(Type::LongIdent(_)));
        let of_itself = may_be_a_case && *name == entity.name;
        let kind = match (found, types.mark) {
            (Some(found), _) if !of_itself => Kind::Abbreviation(found.clone()),
            (_, mark) if may_be_a_case && (of_itself || mark.is_none()) => {
                entity.cases.borrow_mut().push(Named {
                    name: name.clone(),
                    place: self.place(&token.expect("one name has a token")),
                });
                Kind::Plain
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

    /// F# looks an attribute's type up like any other, `XAttribute` before `X`.
    /// No library is read here, so one of these names is taken for FSharp.Core's
    /// unless the project has a type that it could be.
    fn attributes(&self, lists: impl Iterator<Item = AttributeList>) -> Attributes {
        let mut out = Attributes::default();
        for attribute in lists.flat_map(|l| l.attributes().collect::<Vec<_>>()) {
            let Some(last) = attribute.type_name().and_then(|p| names(&p).pop()) else {
                continue;
            };
            let Some(flag) = out.flag(&last) else {
                continue;
            };
            *flag = true;
            let short = last.strip_suffix("Attribute").unwrap_or(&last);
            // A type of the project that has the name leaves a mark (`types`).
            let maybe_ours = |name: &str| {
                let mark = self.environment.entries(Table::Types, name).mark;
                mark.is_some_and(|m| m.cause != Cause::Library)
            };
            out.unknown |= maybe_ours(short) || maybe_ours(&format!("{short}Attribute"));
        }
        out
    }
}
