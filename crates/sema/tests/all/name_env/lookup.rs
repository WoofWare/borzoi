//! How F# reads a path of names: one function for each position that a path can
//! stand in, each a copy of the function of `NameResolution.fs` named beside it.
//!
//! F# tries one reading after another, and takes the first that leads somewhere.
//! Where whether one does isn't known, the later ones are still tried: what is
//! the same in all of them is the answer whichever it is ([`Answer::name`]). So
//! a last name that isn't known leaves the names before it their answers.

use std::ops::ControlFlow;
use std::rc::Rc;

use super::declared::{Access, Cause, Entity, Hides, Kind, Mark, Name, Value};
use super::environment::{Entries, Entry, Environment, Table};
use super::walk::GLOBAL;

/// Where a path stands, with what is read there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    /// An expression, without type arguments after it: which type `X<int>` is isn't
    /// what this says of `X`.
    Expression,
    Pattern,
    /// A type, with a number of type arguments.
    Type(usize),
}

/// What a name of a path is.
#[derive(Debug, Clone)]
pub enum Meaning {
    /// A module, namespace or type on the way to what follows.
    On(Rc<Entity>),
    Value(Rc<Value>),
    /// A case of the union.
    UnionCase(Rc<Entity>),
    /// A case of the active pattern.
    ActivePatternCase(Rc<Value>),
    /// A case of the active pattern whose body this is.
    ActivePatternResult,
    Exception(Rc<Entity>),
    /// The constructor of the type.
    Constructor(Rc<Entity>),
    /// A type, or one whose constructor would be wanted and that has none.
    Type(Rc<Entity>),
    /// A label of the record, or a case of the enum.
    Field(Rc<Entity>),
    /// The pattern declares it.
    New,
}

/// One way to read the path.
#[derive(Debug, Clone)]
struct Reading {
    /// The names that it gives a meaning, from the first. Those after them are
    /// members, or errors.
    names: Vec<Meaning>,
    /// Whether it leads somewhere isn't known, for this.
    unless: Option<Mark>,
}

/// The ways to read a path that F# may have taken, in order. Only the last may
/// be known to lead somewhere.
#[derive(Debug, Clone)]
pub struct Answer(Vec<Reading>);

impl Answer {
    /// What the name with this place in the path is, if the path leads anywhere:
    /// `None` if it's known that nothing has the path, and past the names that
    /// are looked up in modules, namespaces and types.
    pub fn name(&self, i: usize) -> Result<Option<&Meaning>, &Mark> {
        let Some(first) = self.0.first() else {
            return Ok(None);
        };
        let meaning = first.names.get(i);
        if let (Some(mark), None) = (&first.unless, meaning) {
            return Err(mark);
        }
        let agrees = |r: &&Reading| match (r.names.get(i), meaning) {
            (Some(a), Some(b)) => a.is(b),
            (a, b) => a.is_none() && b.is_none(),
        };
        if self.0.iter().all(|r| agrees(&r)) {
            return Ok(meaning);
        }
        let mut marks = self.0.iter().filter_map(|r| r.unless.as_ref());
        Err(marks.next().expect("only the last reading has no mark"))
    }

    /// Whether what the path leads to is known, or that it leads nowhere.
    pub fn is_known(&self) -> bool {
        self.0.iter().all(|r| r.unless.is_none())
    }

    /// How many names of the path what it leads to takes, if that's known.
    pub fn used(&self) -> Option<usize> {
        let last = self.0.last().filter(|_| self.is_known())?;
        Some(last.names.len())
    }
}

impl Meaning {
    /// Whether they're the same thing.
    fn is(&self, other: &Meaning) -> bool {
        match (self, other) {
            (Meaning::On(a), Meaning::On(b))
            | (Meaning::UnionCase(a), Meaning::UnionCase(b))
            | (Meaning::Exception(a), Meaning::Exception(b))
            | (Meaning::Constructor(a), Meaning::Constructor(b))
            | (Meaning::Type(a), Meaning::Type(b))
            | (Meaning::Field(a), Meaning::Field(b)) => Rc::ptr_eq(a, b),
            (Meaning::Value(a), Meaning::Value(b))
            | (Meaning::ActivePatternCase(a), Meaning::ActivePatternCase(b)) => Rc::ptr_eq(a, b),
            (Meaning::ActivePatternResult, Meaning::ActivePatternResult)
            | (Meaning::New, Meaning::New) => true,
            _ => false,
        }
    }
}

/// What `path` means at a place with this environment. [`GLOBAL`] may be its
/// first name, and has no place in the answer.
pub fn look_up(environment: &Environment, path: &[Name], position: Position) -> Answer {
    let (root, path) = match path {
        [global, rest @ ..] if &**global == GLOBAL && !rest.is_empty() => (true, rest),
        _ => (false, path),
    };
    let mut search = Search {
        environment,
        root,
        eyes: Eyes::Here,
        readings: Vec::new(),
    };
    // Whether it stopped is in the readings.
    let _ = match position {
        Position::Expression => search.expression(path),
        Position::Pattern => search.pattern(path),
        Position::Type(arity) => search.type_name(path, arity),
    };
    Answer(search.readings)
}

/// Who may see a declaration. F# looks again for what nobody here may see
/// (`AccessibleFromSomeFSharpCode`), to say so.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Eyes {
    Here,
    Everyone,
}

struct Search<'e> {
    environment: &'e Environment,
    /// The path begins at the root (`global.`).
    root: bool,
    eyes: Eyes,
    readings: Vec<Reading>,
}

/// `Break` is the end of the search, with a reading that leads somewhere.
type Step = ControlFlow<()>;

/// Types to choose from, or marks where there may be one, each with what the
/// path has read on the way to it.
type Candidates = Vec<Result<(Vec<Meaning>, Rc<Entity>), (Vec<Meaning>, Mark)>>;

impl Search<'_> {
    fn found(&mut self, on: &[Meaning], last: Meaning) -> Step {
        let names = on.iter().cloned().chain([last]).collect();
        let unless = None;
        self.readings.push(Reading { names, unless });
        Step::Break(())
    }

    fn perhaps(&mut self, on: &[Meaning], mark: Mark) {
        let (names, unless) = (on.to_vec(), Some(mark));
        self.readings.push(Reading { names, unless });
    }

    fn sees(&self, access: &Access) -> bool {
        self.eyes == Eyes::Everyone || self.environment.sees(access)
    }

    fn sees_entity(&self, entity: &Entity) -> bool {
        self.sees(&entity.access)
    }

    /// The types of a name in the environment, newest first
    /// (`LookupTypeNameInEnvNoArity`).
    fn types_of(&self, name: &str) -> Candidates {
        let table = if self.root {
            Table::RootTypes
        } else {
            Table::Types
        };
        let Entries { known, mark } = self.environment.entries(table, name);
        let known = known.into_iter().filter_map(|e| match e {
            Entry::Entity(e) => Some(Ok((Vec::new(), e))),
            _ => None,
        });
        known.chain(mark.map(|m| Err((Vec::new(), m)))).collect()
    }

    /// `CheckForTypeLegitimacyAndMultipleGenericTypeAmbiguities`, 2794: each type
    /// once, and those with fewer type parameters first. One with none comes
    /// before whatever is older than it, known or not.
    fn by_arity(
        &mut self,
        candidates: Candidates,
        mut each: impl FnMut(&mut Self, &[Meaning], &Rc<Entity>) -> Step,
    ) -> Step {
        let mut seen: Vec<Rc<Entity>> = Vec::new();
        let mut later = Vec::new();
        for candidate in candidates {
            match candidate {
                Err((on, mark)) => self.perhaps(&on, mark),
                Ok((_, entity)) if seen.iter().any(|s| Rc::ptr_eq(s, &entity)) => {}
                Ok((on, entity)) => {
                    seen.push(entity.clone());
                    if entity.arity == 0 {
                        each(self, &on, &entity)?;
                    } else {
                        later.push((on, entity));
                    }
                }
            }
        }
        later.sort_by_key(|(_, entity)| entity.arity);
        for (on, entity) in &later {
            each(self, on, entity)?;
        }
        Step::Continue(())
    }

    /// `ResolveLongIdentAsModuleOrNamespaceThen`, 2923: in each module and
    /// namespace of the name, newest first.
    fn in_modules(
        &mut self,
        name: &str,
        mut each: impl FnMut(&mut Self, &Rc<Entity>) -> Step,
    ) -> Step {
        let table = if self.root {
            Table::RootModules
        } else {
            Table::Modules
        };
        let Entries { known, mark } = self.environment.entries(table, name);
        for entry in known {
            // The table has none that is private to elsewhere.
            if let Entry::Entity(module) = entry {
                each(self, &module)?;
            }
        }
        if let Some(mark) = mark {
            self.perhaps(&[], mark);
        }
        Step::Continue(())
    }

    // ---- types on the way ----------------------------------------------------------

    /// `ResolveLongIdentInTypePrim`, 3062: a case, a label, or a member. A type
    /// of the project has no types in it, and a library's leaves a mark.
    fn in_type(&mut self, entity: &Rc<Entity>, name: &Name, on: &[Meaning]) -> Step {
        let on: Vec<Meaning> = on
            .iter()
            .cloned()
            .chain([Meaning::On(entity.clone())])
            .collect();
        let of = match entity.abbreviated() {
            Ok(of) => of,
            Err(mark) => {
                self.perhaps(&on, mark);
                return Step::Continue(());
            }
        };
        if of.cases.borrow().iter().any(|c| c.name == *name) {
            return self.found(&on, Meaning::UnionCase(of));
        }
        if of.fields().any(|f| f.name == *name) {
            return self.found(&on, Meaning::Field(of));
        }
        let marks = of.contents.borrow().marks.clone();
        let own = marks.into_iter().find(|m| m.may_hide(name, Hides::Members));
        if let Some(mark) = own.or_else(|| self.environment.may_extend(name)) {
            self.perhaps(&on, mark);
        }
        Step::Continue(())
    }

    /// `ResolveObjectConstructorPrim`, 2939.
    fn constructor(&mut self, entity: &Rc<Entity>, on: &[Meaning]) -> Step {
        match entity.has_constructor() {
            Ok(true) => self.found(on, Meaning::Constructor(entity.clone())),
            Ok(false) => Step::Continue(()),
            Err(mark) => {
                self.perhaps(on, mark);
                Step::Continue(())
            }
        }
    }

    /// The types of the name in a module, newest first, with what the path has
    /// read on the way.
    fn types_in(&self, module: &Entity, name: &str, on: &[Meaning]) -> Candidates {
        let contents = module.contents.borrow();
        let types = contents.entities.iter().rev();
        let types = types.filter(|e| !e.is_module_or_namespace() && *e.name == *name);
        let types = types.filter(|e| self.sees_entity(e));
        types.map(|e| Ok((on.to_vec(), e.clone()))).collect()
    }

    /// What isn't known of a module's contents comes before all that is.
    fn marks_in(&mut self, module: &Entity, name: &str, on: &[Meaning]) {
        let marks = module.contents.borrow().marks.clone();
        if let Some(mark) = marks.into_iter().find(|m| m.may_hide(name, Hides::Items)) {
            self.perhaps(on, mark);
        }
    }

    // ---- expressions -----------------------------------------------------------------

    /// `ResolveExprLongIdentPrim`, 3465.
    fn expression(&mut self, path: &[Name]) -> Step {
        let [name, rest @ ..] = path else {
            return Step::Continue(());
        };
        if rest.is_empty() {
            // One name after `global` is a bare one (3473).
            self.root = false;
            return self.bare_expression(name);
        }
        // A type in the table of expressions counts for nothing before a dot.
        let mut item = None;
        if !self.root {
            let Entries { known, mark } = self.environment.entries(Table::Unqualified, name);
            match known.first() {
                Some(Entry::Constructor(_)) => {}
                Some(Entry::Value(value)) => return self.found(&[], Meaning::Value(value.clone())),
                Some(other) => item = Some(meaning(other)),
                None => mark.into_iter().for_each(|mark| self.perhaps(&[], mark)),
            }
        }
        for eyes in [Eyes::Here, Eyes::Everyone] {
            self.eyes = eyes;
            self.in_modules(name, |s, m| s.expression_in(m, rest, &[]))?;
            let types = self.types_of(name);
            self.by_arity(types, |s, on, t| s.in_type(t, &rest[0], on))?;
            if let Some(item) = item.take() {
                return self.found(&[], item);
            }
        }
        Step::Continue(())
    }

    fn bare_expression(&mut self, name: &Name) -> Step {
        let Entries { known, mark } = self.environment.entries(Table::Unqualified, name);
        let is_type = |e: &&Entry| matches!(e, Entry::Constructor(_));
        let is_type_first = known.first().is_some_and(|e| is_type(&e));
        match known.first() {
            Some(first) if !is_type_first => return self.found(&[], meaning(first)),
            Some(_) => {
                // Types that follow one another share the entry (1569).
                let types = known.iter().take_while(is_type);
                let mut types: Candidates = types
                    .filter_map(|e| match e {
                        Entry::Constructor(t) => Some(Ok((Vec::new(), t.clone()))),
                        _ => None,
                    })
                    .collect();
                if types.len() == known.len() {
                    types.extend(mark.map(|m| Err((Vec::new(), m))));
                }
                self.by_arity(types, |s, on, t| s.constructor(t, on))?;
            }
            None => mark.into_iter().for_each(|mark| self.perhaps(&[], mark)),
        }
        // `ctorSearch`, 3516.
        let types = self.types_of(name);
        self.by_arity(types, |s, on, t| s.constructor(t, on))?;
        if is_type_first {
            return Step::Continue(());
        }
        // `tyconSearch`, 3539.
        let types = self.types_of(name);
        self.by_arity(types, |s, on, t| s.found(on, Meaning::Type(t.clone())))
    }

    /// `ResolveExprLongIdentInModuleOrNamespace`, 3328. Whether a module on the way
    /// is private needn't be asked: all that is in it is private too.
    fn expression_in(&mut self, module: &Rc<Entity>, path: &[Name], on: &[Meaning]) -> Step {
        let [name, rest @ ..] = path else {
            return Step::Continue(());
        };
        let on: Vec<Meaning> = on
            .iter()
            .cloned()
            .chain([Meaning::On(module.clone())])
            .collect();
        self.marks_in(module, name, &on);
        if let Some(value) = module.value(name).filter(|v| self.sees(&v.access)) {
            return self.found(&on, Meaning::Value(value));
        }
        if let Some(exception) = module.exception(name).filter(|e| self.sees_entity(e)) {
            return self.found(&on, Meaning::Exception(exception));
        }
        let union = module
            .union_with(name)
            .filter(|u| self.sees(&u.inner_access));
        if let Some(union) = union.as_ref().filter(|u| !u.require_qualified_access) {
            return self.found(&on, Meaning::UnionCase(union.clone()));
        }
        let types = self.types_in(module, name, &on);
        self.by_arity(types, |s, on, t| match rest.first() {
            None => s.constructor(t, on),
            Some(next) => s.in_type(t, next, on),
        })?;
        if !rest.is_empty()
            && let Some(inner) = module.inside(name)
        {
            self.expression_in(&inner, rest, &on)?;
        }
        match union {
            Some(union) => self.found(&on, Meaning::UnionCase(union)),
            None => Step::Continue(()),
        }
    }

    // ---- patterns -----------------------------------------------------------------------

    /// `ResolvePatternLongIdentPrim`, 3764.
    fn pattern(&mut self, path: &[Name]) -> Step {
        let [name, rest @ ..] = path else {
            return Step::Continue(());
        };
        let Some(next) = rest.first() else {
            if self.root {
                return Step::Continue(());
            }
            let Entries { known, mark } = self.environment.entries(Table::Pattern, name);
            return match (known.first(), mark) {
                (Some(first), _) => self.found(&[], meaning(first)),
                (None, None) => self.found(&[], Meaning::New),
                (None, Some(mark)) => {
                    self.perhaps(&[], mark);
                    self.found(&[], Meaning::New)
                }
            };
        };
        for eyes in [Eyes::Here, Eyes::Everyone] {
            self.eyes = eyes;
            // Types come first here (3833), newest first whatever their arity.
            for candidate in self.types_of(name) {
                match candidate {
                    Ok((on, entity)) => self.in_type(&entity, next, &on)?,
                    Err((on, mark)) => self.perhaps(&on, mark),
                }
            }
            self.in_modules(name, |s, m| s.pattern_in(m, rest, &[]))?;
        }
        Step::Continue(())
    }

    /// `ResolvePatternLongIdentInModuleOrNamespace`, 3682.
    fn pattern_in(&mut self, module: &Rc<Entity>, path: &[Name], on: &[Meaning]) -> Step {
        let [name, rest @ ..] = path else {
            return Step::Continue(());
        };
        let on: Vec<Meaning> = on
            .iter()
            .cloned()
            .chain([Meaning::On(module.clone())])
            .collect();
        self.marks_in(module, name, &on);
        if let Some(union) = module
            .union_with(name)
            .filter(|u| self.sees(&u.inner_access))
        {
            return self.found(&on, Meaning::UnionCase(union));
        }
        if let Some(exception) = module.exception(name).filter(|e| self.sees_entity(e)) {
            return self.found(&on, Meaning::Exception(exception));
        }
        if let Some(value) = module
            .active_pattern_with(name)
            .filter(|v| self.sees(&v.access))
        {
            return self.found(&on, Meaning::ActivePatternCase(value));
        }
        if let Some(value) = module.value(name).filter(|v| self.sees(&v.access)) {
            return self.found(&on, Meaning::Value(value));
        }
        for candidate in self.types_in(module, name, &on) {
            let Ok((on, entity)) = candidate else {
                continue;
            };
            match rest.first() {
                None => self.constructor(&entity, &on)?,
                Some(next) => self.in_type(&entity, next, &on)?,
            }
        }
        if !rest.is_empty()
            && let Some(inner) = module.inside(name)
        {
            self.pattern_in(&inner, rest, &on)?;
        }
        Step::Continue(())
    }

    // ---- types ---------------------------------------------------------------------------

    /// `ResolveTypeLongIdentPrim`, 3983.
    fn type_name(&mut self, path: &[Name], arity: usize) -> Step {
        let [name, rest @ ..] = path else {
            return Step::Continue(());
        };
        if rest.is_empty() {
            // `LookupTypeNameInEnvHaveArity`: the newest of that arity, or else
            // the newest.
            let types = self.types_of(name);
            let known: Vec<&Rc<Entity>> = types.iter().flatten().map(|(_, t)| t).collect();
            if let Some(exact) = known.iter().find(|t| t.arity == arity) {
                return self.found(&[], Meaning::Type((*exact).clone()));
            }
            if let Some(Err((on, mark))) = types.last() {
                self.perhaps(on, mark.clone());
            }
            return match known.first() {
                Some(newest) => self.found(&[], Meaning::Type((*newest).clone())),
                None => Step::Continue(()),
            };
        }
        // A type of the project has no types in it, so only what isn't known of
        // the first name could matter there: that, or what it's another name for.
        if !self.root {
            for candidate in self.types_of(name) {
                match candidate {
                    Err((on, mark)) => self.perhaps(&on, mark),
                    Ok((on, entity)) => self.type_in_library_type(&entity, &on),
                }
            }
        }
        for (eyes, arity) in [(Eyes::Here, Some(arity)), (Eyes::Everyone, None)] {
            self.eyes = eyes;
            let mut all = Candidates::new();
            let before = self.readings.len();
            let _ = self.in_modules(name, |s, m| {
                s.type_in(m, rest, arity, &[], &mut all);
                Step::Continue(())
            });
            // The marks of the table are older than all that was found in it.
            let older = self.readings.split_off(before);
            let older = older
                .into_iter()
                .filter_map(|r| Some(Err((r.names, r.unless?))));
            all.extend(older);
            self.by_arity(all, |s, on, t| s.found(on, Meaning::Type(t.clone())))?;
        }
        Step::Continue(())
    }

    /// `ResolveNestedTypeThroughAbbreviation`, 3864: a type that is another name for
    /// a library's has the types in that, as the library's own has.
    fn type_in_library_type(&mut self, entity: &Rc<Entity>, on: &[Meaning]) {
        if let Some(mark) = entity.may_have_types() {
            let on: Vec<Meaning> = on
                .iter()
                .cloned()
                .chain([Meaning::On(entity.clone())])
                .collect();
            self.perhaps(&on, mark);
        }
    }

    /// `ResolveTypeLongIdentInModuleOrNamespace`, 3944: all that there are.
    fn type_in(
        &self,
        module: &Rc<Entity>,
        path: &[Name],
        arity: Option<usize>,
        on: &[Meaning],
        all: &mut Candidates,
    ) {
        let [name, rest @ ..] = path else { return };
        let on: Vec<Meaning> = on
            .iter()
            .cloned()
            .chain([Meaning::On(module.clone())])
            .collect();
        let marks = module.contents.borrow().marks.clone();
        if let Some(mark) = marks
            .into_iter()
            .find(|m| m.may_hide(name, Hides::Anything))
        {
            all.push(Err((on.clone(), mark)));
        }
        if !rest.is_empty() {
            for (on, entity) in self.types_in(module, name, &on).into_iter().flatten() {
                if let Some(mark) = entity.may_have_types() {
                    let on = on.into_iter().chain([Meaning::On(entity)]).collect();
                    all.push(Err((on, mark)));
                }
            }
            if let Some(inner) = module.inside(name) {
                self.type_in(&inner, rest, arity, &on, all);
            }
            return;
        }
        let Some(arity) = arity else {
            return all.extend(self.types_in(module, name, &on));
        };
        // `LookupTypeNameInEntityHaveArity`, 1209: the first of that arity, or of
        // none, whether or not it's private.
        let contents = module.contents.borrow();
        let of = |n: usize| {
            let mut types = contents
                .entities
                .iter()
                .filter(|e| !e.is_module_or_namespace());
            types.find(|e| *e.name == **name && e.arity == n).cloned()
        };
        let found = of(arity).or_else(|| of(0)).filter(|t| self.sees_entity(t));
        all.extend(found.map(|t| Ok((on, t))));
    }
}

fn meaning(entry: &Entry) -> Meaning {
    match entry {
        Entry::Value(v) => Meaning::Value(v.clone()),
        Entry::UnionCase(u) => Meaning::UnionCase(u.clone()),
        Entry::ActivePatternCase(v) => Meaning::ActivePatternCase(v.clone()),
        Entry::ActivePatternResult => Meaning::ActivePatternResult,
        Entry::Exception(e) => Meaning::Exception(e.clone()),
        Entry::Constructor(e) | Entry::Entity(e) => Meaning::Type(e.clone()),
    }
}

impl Entity {
    /// `AllValsByLogicalName`: the first of the name.
    fn value(&self, name: &str) -> Option<Rc<Value>> {
        let contents = self.contents.borrow();
        contents.values.iter().find(|v| *v.name == *name).cloned()
    }

    /// `ActivePatternElemsOfModuleOrNamespace`, 135: the last with the case.
    fn active_pattern_with(&self, name: &str) -> Option<Rc<Value>> {
        let contents = self.contents.borrow();
        let mut values = contents.values.iter().rev();
        values
            .find(|v| v.cases.iter().any(|c| **c == *name))
            .cloned()
    }

    /// `ExceptionDefinitionsByDemangledName`: the first of the name.
    fn exception(&self, name: &str) -> Option<Rc<Entity>> {
        let contents = self.contents.borrow();
        let mut exceptions = contents.entities.iter().filter(|e| e.is_exception());
        exceptions.find(|e| *e.name == *name).cloned()
    }

    /// `TryFindTypeWithUnionCase`, 78: the first union with the case.
    fn union_with(&self, name: &str) -> Option<Rc<Entity>> {
        let contents = self.contents.borrow();
        let has = |e: &&Rc<Entity>| e.cases.borrow().iter().any(|c| *c.name == *name);
        contents.entities.iter().find(has).cloned()
    }

    /// Why it may have types in it, if it's a type that may.
    fn may_have_types(self: &Rc<Self>) -> Option<Mark> {
        let of = match self.abbreviated() {
            Ok(of) => of,
            Err(mark) => return Some(mark),
        };
        let contents = of.contents.borrow();
        let hides = |m: &&Mark| matches!(m.hides, Hides::Anything);
        contents.marks.iter().find(hides).cloned()
    }

    /// Whether it's another name for a tuple.
    pub fn is_of_tuple(self: &Rc<Self>) -> bool {
        let of = self.abbreviated();
        of.is_ok_and(|e| matches!(*e.kind.borrow(), Kind::AbbreviatesTuple { .. }))
    }

    /// Whether an expression may stand for its constructor.
    fn has_constructor(self: &Rc<Self>) -> Result<bool, Mark> {
        let of = self.abbreviated()?;
        if let Kind::AbbreviatesTuple { .. } = *of.kind.borrow() {
            return Ok(true);
        }
        of.constructor.ok_or_else(|| Mark {
            cause: Cause::NotCopied,
            hides: Hides::Constructor,
            name: Some(of.name.clone()),
        })
    }
}
