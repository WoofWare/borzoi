//! What a project declares, as F#'s tree of entities (`Entity` and
//! `ModuleOrNamespaceType` in its `TypedTree.fs`), and the marks for what isn't
//! known of it.

use std::cell::RefCell;
use std::rc::Rc;

use borzoi_cst::lexer::{Token, lex};

use crate::common::name_tables::Place;

pub type Name = Rc<str>;

/// Why something isn't known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cause {
    /// A library may have the name, and none is read.
    Library,
    /// The reader left something of a library out, and says so.
    NotRead,
    /// The reader gives a union without cases where its representation is private
    /// and where its library's signature hides it. F# has the cases of the first in
    /// its tables, and none of the second.
    HiddenCases,
    /// An F# library's signature may hide what a class or record is, and then F#
    /// takes it for neither. The reader gives both alike.
    HiddenRepresentation,
    /// Only the library's F# signature has it, and the reader doesn't give it.
    OnlyInSignature,
    /// The project may see the internals of a library, which the reader doesn't say.
    Internal,
    /// What an abbreviation of a library stands for isn't followed.
    Abbreviation,
    /// A form of declaration that the walk doesn't follow yet.
    NotCopied,
}

/// The kinds of entry that something unknown may add.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Hides {
    /// Any of them.
    Anything,
    /// A type's own entry among those that may have a constructor.
    Constructor,
    /// What is named in expressions and patterns.
    Items,
    /// What is named in expressions alone, like a local value.
    Expressions,
    /// A label of a record.
    Labels,
    /// Members of a type, extensions included.
    Members,
}

/// Something that isn't known. It stands where what it hides would, so whoever
/// looks for a name that it may hide finds it before anything older.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub cause: Cause,
    pub hides: Hides,
    /// The one name that it may hide, or `None` for any.
    pub name: Option<Name>,
}

impl Mark {
    pub fn may_hide(&self, name: &str, kind: Hides) -> bool {
        let kinds = self.hides == Hides::Anything || self.hides == kind;
        kinds && self.name.as_deref().is_none_or(|n| n == name)
    }
}

/// Who may see a declaration: whoever is inside each of these modules and
/// namespaces, given by its path. Private to nothing is public.
pub type Access = Rc<[Rc<[Name]>]>;

/// What F# makes of a type's definition, as far as names go
/// (`TyconRepresentation`).
#[derive(Debug, Clone)]
pub enum Kind {
    Namespace,
    Module,
    /// A class, struct, enum or delegate, or a union or record that is a struct:
    /// the types that go in the tables of expressions, for their constructor
    /// (`mayHaveConstruction`, NameResolution.fs:1559).
    Constructed,
    /// An interface, or a union or record that isn't a struct.
    Plain,
    Exception,
    /// Another name for a type of the project.
    Abbreviation(Rc<Entity>),
    /// Another name for a tuple.
    AbbreviatesTuple {
        is_struct: bool,
    },
    /// Another name for a function.
    AbbreviatesNoClass,
    /// A class, if its library's signature says so.
    PerhapsConstructed(Mark),
    /// Another name for something that isn't known.
    AbbreviatesUnknown(Mark),
}

/// A namespace, module, type or exception.
#[derive(Debug)]
pub struct Entity {
    pub name: Name,
    /// The number of its type parameters.
    pub arity: usize,
    pub place: Place,
    pub access: Access,
    pub kind: RefCell<Kind>,
    pub auto_open: bool,
    pub require_qualified_access: bool,
    /// Who may see a union's cases, whose representation may be private.
    pub inner_access: Access,
    /// Whether an expression may stand for a constructor of it, if that's known.
    pub constructor: Option<bool>,
    /// A union's.
    pub cases: RefCell<Vec<Named>>,
    /// A record's.
    pub labels: Vec<Named>,
    /// An enum's cases, or an exception's fields.
    pub other_fields: Vec<Named>,
    /// What a module or namespace holds. A type has only marks, for members.
    pub contents: RefCell<Contents>,
}

/// Part of a type's definition.
#[derive(Debug, Clone)]
pub struct Named {
    pub name: Name,
    pub place: Place,
}

/// A value, function or active pattern of a module or an expression.
#[derive(Debug, Clone)]
pub struct Value {
    pub name: Name,
    pub place: Place,
    pub access: Access,
    /// It may stand in a pattern (`[<Literal>]`).
    pub literal: bool,
    /// The cases of an active pattern.
    pub cases: Vec<Name>,
}

/// What a module or namespace holds, as declared.
#[derive(Debug, Default, Clone)]
pub struct Contents {
    pub entities: Vec<Rc<Entity>>,
    pub values: Vec<Rc<Value>>,
    pub marks: Vec<Mark>,
}

impl Entity {
    pub fn is_module_or_namespace(&self) -> bool {
        matches!(*self.kind.borrow(), Kind::Module | Kind::Namespace)
    }

    /// What has a value under the type's name.
    pub fn fields(&self) -> impl Iterator<Item = &Named> {
        self.labels.iter().chain(&self.other_fields)
    }

    /// Whether it's the generic type ``X`1`` by that name (`KeyTyconByAccessNames`).
    pub fn is_named_in_full(&self, name: &str) -> bool {
        let short = name.strip_suffix(&format!("`{}", self.arity));
        self.arity > 0 && short == Some(&*self.name)
    }

    /// Whether F# has a constructor of it in its tables by its name. One of a
    /// generic type is there by the name as it would be written
    /// (`Entity.GetDisplayName`), and so `` ``lazy`` `` is by no name that a path can
    /// have.
    pub fn is_named_plainly(&self) -> bool {
        // F# writes these without backticks, though they are reserved.
        if self.arity == 0 || ["mod", "fixed"].contains(&&*self.name) {
            return true;
        }
        let mut tokens = lex(&self.name).map(|(token, _)| token);
        matches!(tokens.next(), Some(Ok(Token::Ident(_)))) && tokens.next().is_none()
    }

    pub fn is_exception(&self) -> bool {
        matches!(*self.kind.borrow(), Kind::Exception)
    }

    /// The type that this is another name for, or itself if it's none: also one that
    /// stands for a tuple or a function, which no entity here is.
    pub fn abbreviated(self: &Rc<Self>) -> Result<Rc<Entity>, Mark> {
        match &*self.kind.borrow() {
            Kind::Abbreviation(of) => of.abbreviated(),
            Kind::AbbreviatesUnknown(mark) => Err(mark.clone()),
            _ => Ok(self.clone()),
        }
    }

    pub fn is_abbreviation(&self) -> bool {
        matches!(
            *self.kind.borrow(),
            Kind::Abbreviation(_)
                | Kind::AbbreviatesTuple { .. }
                | Kind::AbbreviatesNoClass
                | Kind::AbbreviatesUnknown(_)
        )
    }

    /// Whether it's another name for `other`, or that itself.
    pub fn stands_for(&self, other: &Entity) -> bool {
        std::ptr::eq(self, other)
            || matches!(&*self.kind.borrow(), Kind::Abbreviation(of) if of.stands_for(other))
    }

    /// Whether it goes in the table of expressions for its constructor, or the
    /// mark that keeps that from being known.
    pub fn constructed(&self) -> Result<bool, Mark> {
        match &*self.kind.borrow() {
            Kind::Constructed => Ok(true),
            Kind::Abbreviation(of) => of.constructed(),
            Kind::AbbreviatesUnknown(mark) | Kind::PerhapsConstructed(mark) => Err(mark.clone()),
            Kind::Namespace
            | Kind::Module
            | Kind::Plain
            | Kind::Exception
            | Kind::AbbreviatesNoClass => Ok(false),
            Kind::AbbreviatesTuple { is_struct } => Ok(*is_struct),
        }
    }

    /// The module or namespace of a name in it: the first, if it holds several
    /// (`ModulesAndNamespacesByDemangledName`).
    pub fn inside(&self, name: &str) -> Option<Rc<Entity>> {
        let contents = self.contents.borrow();
        let mut found = contents.entities.iter();
        found
            .find(|e| e.is_module_or_namespace() && *e.name == *name)
            .cloned()
    }

    /// Declare everything that `from` holds in this namespace too. A file may
    /// give a namespace several times, and later files see it as one
    /// (`CombineCcuContentFragments`).
    pub fn take_in(self: &Rc<Self>, from: &Rc<Entity>) {
        let Contents {
            entities,
            values,
            marks,
        } = from.contents.borrow().clone();
        for entity in entities {
            let namespace = |e: &Entity| matches!(*e.kind.borrow(), Kind::Namespace);
            let same = self
                .inside(&entity.name)
                .filter(|e| namespace(e) && namespace(&entity));
            let into = match same {
                Some(same) => same,
                None if namespace(&entity) => {
                    // A new one: `entity` itself is in the environment of its own
                    // fragment, which mustn't change.
                    let copy = Rc::new(Entity::new(
                        &entity.name,
                        entity.place.clone(),
                        Kind::Namespace,
                    ));
                    self.contents.borrow_mut().entities.push(copy.clone());
                    copy
                }
                None => {
                    self.contents.borrow_mut().entities.push(entity);
                    continue;
                }
            };
            into.take_in(&entity);
        }
        let mut contents = self.contents.borrow_mut();
        contents.values.extend(values);
        contents.marks.extend(marks);
    }

    /// The one of the name that F#'s signatures give it: for a module, that of its
    /// class.
    pub fn inside_by_logical_name(&self, name: &str) -> Option<Rc<Entity>> {
        let contents = self.contents.borrow();
        let is_it = |e: &&Rc<Entity>| match &e.place {
            Place::Referenced { path, .. } => path.last().is_some_and(|n| n == name),
            Place::Project { .. } => false,
        };
        contents.entities.iter().find(is_it).cloned()
    }

    /// One that is public, and has nothing yet.
    pub fn new(name: &Name, place: Place, kind: Kind) -> Self {
        Entity {
            name: name.clone(),
            arity: 0,
            place,
            access: Rc::from([]),
            kind: RefCell::new(kind),
            auto_open: false,
            require_qualified_access: false,
            inner_access: Rc::from([]),
            constructor: Some(false),
            cases: RefCell::default(),
            other_fields: Vec::new(),
            labels: Vec::new(),
            contents: RefCell::default(),
        }
    }
}
