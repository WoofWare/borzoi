//! Properties of a library that `[<CompiledName>]` renames, compared with F#.
//!
//! ```fsharp
//! type T() =
//!     [<CompiledName("Shared")>]
//!     static member First = 1
//!
//!     [<CompiledName("Shared")>]
//!     static member Second = "s"
//! ```
//!
//! The compiled property is `Shared`, and F# code uses `First` and `Second`.
//! What the metadata says of it can be of either. So borzoi gives no answer for
//! any of the three names on `T`, or on a type that may inherit from it, and mustn't
//! take an older or an inherited member of the name instead.
//!
//! [`a_renamed_property_gets_no_answer`] writes a library that crosses the ways to
//! define such a property, and uses every name of it, in its DLL and in its reference
//! assembly. `First` is `O` there, `Second` is `P` and `Shared` is `S`. An older type
//! has these names too. So has it `Q`, which the newer one has as well, renamed
//! nowhere, and `R`, which it doesn't: borzoi has to answer for both.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use borzoi_assembly::{Ecma335Assembly, EcmaView, Entity, Member, Obsolete, Primitive, TypeRef};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange, TextSize};
use borzoi_sema::{
    AbbreviationVisibility, AssemblyEnv, InferredFile, PrecedingTypes, ProjectItems, Resolution,
    StaticLookup, SyntaxRecovery, infer_file, resolve_file,
};

use crate::common::use_grade::{
    FileBuilder, GradedProject, OurVerdict, Site, grade_project_with_refs,
};
use crate::common::{
    OverAnOlderLibrary, build_over_an_older_library, ensure_system_runtime_dll, fsharp_core_bytes,
};

/// The type of a member here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ty {
    Int,
    Text,
    Char,
    Byte,
}

impl Ty {
    fn name(self) -> &'static str {
        match self {
            Ty::Int => "int",
            Ty::Text => "string",
            Ty::Char => "char",
            Ty::Byte => "byte",
        }
    }

    fn value(self) -> &'static str {
        match self {
            Ty::Int => "1",
            Ty::Text => "\"s\"",
            Ty::Char => "'q'",
            Ty::Byte => "4uy",
        }
    }

    fn matches(self, ty: &TypeRef) -> bool {
        match self {
            Ty::Int => *ty == TypeRef::Primitive(Primitive::I4),
            Ty::Text => *ty == TypeRef::Primitive(Primitive::String),
            Ty::Char => *ty == TypeRef::Primitive(Primitive::Char),
            Ty::Byte => *ty == TypeRef::Primitive(Primitive::U1),
        }
    }
}

/// What a library declares under one F# name.
#[derive(Clone, Copy, Debug)]
struct Declared {
    ty: Ty,
    renamed: bool,
    /// Whether it is `[<Obsolete("old")>]`.
    obsolete: bool,
}

/// A library being written, and what it declares, by the full F# name.
#[derive(Default)]
struct Library {
    old: String,
    new: String,
    /// What the newer one inherits from and borzoi doesn't read.
    unread: String,
    declared: BTreeMap<String, Declared>,
}

/// The members of an [`Owner::Implementer`] or an [`Owner::Sibling`].
const OWN: &str = "    static member O = 'q'\n    static member S = 'q'\n";

impl Library {
    /// Those of [`OWN`].
    fn declare_own(&mut self, of: &str) {
        for name in ["O", "S"] {
            let own = Declared {
                ty: Ty::Char,
                renamed: false,
                obsolete: false,
            };
            self.declare(of, name, own);
        }
    }

    fn declare(&mut self, of: &str, name: &str, declared: Declared) {
        self.declared.insert(format!("{of}.{name}"), declared);
    }

    /// The members of an older type or module, which nothing renames.
    fn declare_older(&mut self, of: &str, names: &[&str]) {
        for name in names {
            let ty = Ty::Byte;
            self.declare(
                of,
                name,
                Declared {
                    ty,
                    renamed: false,
                    obsolete: false,
                },
            );
        }
    }

    /// Build it, with what is older in a library of its own.
    fn build(&self, project: &str, name: &str) -> OverAnOlderLibrary {
        let older = format!("namespace Old\n{}", self.old);
        let newer = format!("namespace New\n{}", self.new);
        let unread = format!("namespace Unread\n{}", self.unread);
        let unread = (!self.unread.is_empty()).then_some(unread.as_str());
        build_over_an_older_library(project, name, &older, &newer, unread)
    }
}

/// How the two members of a type or module share names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Names {
    /// `O` compiles to `S`. `P` isn't renamed.
    Alone,
    /// Both compile to `S`.
    BothRenamed,
    /// `O` compiles to `S`, and the other is called `S`.
    OneRenamed,
    /// `A` compiles to `B`, and `B` to `A`.
    Swapped,
    /// As `Alone`, and the first member is called `get_Z`.
    LikeAccessor,
    /// `O` compiles to `get_X`, and the second is `X`, which isn't renamed.
    ToAccessor,
    /// `V` compiles to `V`, so nothing is renamed, and the second is `W`, which
    /// an extension property of the library compiles to.
    Itself,
    /// `W` compiles to `V`. They are names of another type's properties too,
    /// which nothing renames.
    Elsewhere,
}

impl Names {
    /// The F# name of the first member.
    fn first(self) -> &'static str {
        match self {
            Names::LikeAccessor => "get_Z",
            Names::Swapped => "A",
            Names::Elsewhere => "W",
            Names::Itself => "V",
            _ => "O",
        }
    }

    /// Every name that a type or module of this kind, an older one or its base
    /// may have.
    fn used(self) -> Vec<&'static str> {
        let own: &[&str] = match self {
            Names::LikeAccessor => &["get_Z"],
            Names::Swapped => &["A", "B"],
            Names::Elsewhere => &["V", "W"],
            Names::ToAccessor => &["X", "get_X"],
            Names::Itself => &["V", "W"],
            _ => &[],
        };
        [&ALL, own].concat()
    }

    /// Those of them that an older type has. One can't have both a property `X` and a
    /// `get_X`, and the newer type always has an `X`.
    fn of_older(self) -> Vec<&'static str> {
        let used = self.used().into_iter();
        used.filter(|&name| name != "X").collect()
    }

    /// The names of the renamed members, both as F# has them and as they are
    /// compiled. None of them may have an answer.
    fn refused(self) -> Vec<&'static str> {
        let (second, first_compiled, second_compiled) = self.of();
        let mut out = vec![];
        if self.first() != first_compiled {
            out.extend([self.first(), first_compiled]);
        }
        if let Some(second_compiled) = second_compiled {
            out.extend([second, second_compiled]);
        }
        out
    }

    /// The F# name of the second member, and what each compiles to if it is
    /// renamed.
    fn of(self) -> (&'static str, &'static str, Option<&'static str>) {
        match self {
            Names::Alone | Names::LikeAccessor => ("P", "S", None),
            Names::Elsewhere => ("P", "V", None),
            Names::BothRenamed => ("P", "S", Some("S")),
            Names::OneRenamed => ("S", "S", None),
            Names::Swapped => ("B", "B", Some("A")),
            Names::ToAccessor => ("X", "get_X", None),
            Names::Itself => ("W", "V", None),
        }
    }
}

const ACCESSES: [&str; 3] = ["", "private ", "internal "];
const ALL: [&str; 5] = ["O", "P", "S", "Q", "R"];

fn attributes(names: &[Option<String>]) -> String {
    let names: Vec<&str> = names.iter().flatten().map(String::as_str).collect();
    if names.is_empty() {
        return String::new();
    }
    format!("    [<{}>]\n", names.join("; "))
}

fn compiled_name(name: Option<&str>) -> Option<String> {
    name.map(|name| format!("CompiledName(\"{name}\")"))
}

/// `source` as the contents of a module.
fn indented(source: &str) -> String {
    source.lines().map(|l| format!("    {l}\n")).collect()
}

/// What a type of the grid is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    /// With a base type that has the names too, if the members are of
    /// instances.
    Class,
    Generic,
    Measured,
    Struct,
    Record,
    Union,
    /// A class in a module, which writes the compiled names as sums of strings.
    InModule,
    /// A class with its members in a `type T with` after it.
    Augmented,
    /// It inherits the members from a `Class`.
    Heir,
    /// It inherits them from a `Generic`.
    HeirOfGeneric,
    /// It inherits them from an `InModule`.
    HeirOfInModule,
    /// With static members only.
    Interface,
    /// An interface that inherits an `Interface`.
    HeirOfInterface,
    /// A class with an `Interface`, whose static members F# doesn't look for here, and
    /// with an `O` and an `S` of its own.
    Implementer,
    /// A class with an `O` and an `S`, beside a generic one of its name that compiles its
    /// own `O` to `S`. By path, the name can mean either class, so borzoi has no answer.
    Sibling,
    /// It inherits them from a class that borzoi doesn't read.
    HeirOfUnread,
    /// An interface that inherits one that borzoi doesn't read.
    HeirOfUnreadInterface,
}

/// A type of the grid: its name, and how to write it as a type.
struct Type {
    owner: Owner,
    is_static: bool,
    name: String,
    written: String,
    /// The names that the program uses.
    used: Vec<&'static str>,
    /// The members that F# code can use here, with their accessors and types.
    visible: Vec<(&'static str, Accessors, Ty)>,
    names: Names,
    /// The names that mustn't have an answer.
    refused: Vec<&'static str>,
    /// Whether the two members only have getters, and come in the order of their
    /// names here.
    is_simple: bool,
}

impl Owner {
    /// Whether it is a class, written with its constructor.
    fn has_constructor(self) -> bool {
        !matches!(
            self,
            Owner::Struct | Owner::Record | Owner::Union | Owner::Interface
        )
    }

    /// Whether it inherits from `Old.Base`, if its members are of instances.
    fn has_base(self) -> bool {
        matches!(
            self,
            Owner::Class
                | Owner::Generic
                | Owner::InModule
                | Owner::Augmented
                | Owner::Heir
                | Owner::HeirOfGeneric
                | Owner::HeirOfInModule
        )
    }

    /// Whether it inherits its static members, from a type that borzoi reads.
    fn inherits_what_is_read(self) -> bool {
        matches!(
            self,
            Owner::Heir | Owner::HeirOfGeneric | Owner::HeirOfInModule | Owner::HeirOfInterface
        )
    }

    /// Whether `open type` leaves out what it inherits, which is all it has.
    fn only_inherits(self) -> bool {
        match self {
            Owner::Heir
            | Owner::HeirOfGeneric
            | Owner::HeirOfInModule
            | Owner::HeirOfInterface
            | Owner::HeirOfUnread
            | Owner::HeirOfUnreadInterface => true,
            Owner::Class
            | Owner::Generic
            | Owner::Measured
            | Owner::Struct
            | Owner::Record
            | Owner::Union
            | Owner::InModule
            | Owner::Augmented
            | Owner::Interface
            | Owner::Implementer
            | Owner::Sibling => false,
        }
    }
}

/// What a use does with a property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Read,
    Assign,
}

/// The accessors of a property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Accessors {
    Get,
    Set,
    Both,
    /// `with private get, set`, and `with get, private set`.
    PrivateGet,
    PrivateSet,
    /// `member val`, which compiles each accessor to a property of its own if it
    /// is renamed: the attribute is only the getter's.
    Auto,
    AutoPrivateGet,
    AutoPrivateSet,
    /// A getter and a setter, and the attribute is on one alone.
    OnGetter,
    OnSetter,
    /// A getter and a setter, which the compiler makes static on an instance too.
    AsStatic,
    /// A getter that takes an index.
    Indexer,
    /// None: it is a `[<CLIEvent>]`, which to F# is a property. The compiler writes an
    /// event, which keeps the F# name, and a property, which is renamed.
    Event,
}

impl Accessors {
    const WRITTEN: [Accessors; 3] = [Accessors::Get, Accessors::Set, Accessors::Both];
    /// The others, which only matter for a member that others can use.
    const OTHERS: [Accessors; 10] = [
        Accessors::PrivateGet,
        Accessors::PrivateSet,
        Accessors::Auto,
        Accessors::AutoPrivateGet,
        Accessors::AutoPrivateSet,
        Accessors::OnGetter,
        Accessors::OnSetter,
        Accessors::AsStatic,
        Accessors::Indexer,
        Accessors::Event,
    ];

    fn is_automatic(self) -> bool {
        use Accessors::{Auto, AutoPrivateGet, AutoPrivateSet};
        matches!(self, Auto | AutoPrivateGet | AutoPrivateSet)
    }
}

impl Way {
    fn describe(self) -> &'static str {
        match self {
            Way::Read => "read",
            Way::Assign => "assign",
        }
    }
}

impl Type {
    /// See [`Use::is_plain`].
    fn is_plain(&self, name: &str) -> bool {
        match self.names {
            _ if [Owner::Implementer, Owner::Sibling].contains(&self.owner) => {
                ["O", "S"].contains(&name)
            }
            _ if self.refused.contains(&name) => false,
            Names::Itself => ["V", "W"].contains(&name),
            // The reader leaves a record's or union's renamed property out, and `open type`
            // takes one called `get_X` for an accessor of `X`.
            Names::ToAccessor => {
                name == "X" && ![Owner::Record, Owner::Union].contains(&self.owner)
            }
            _ => false,
        }
    }

    /// Whether a use by path, or on an instance, finds only what the type itself
    /// has. F# doesn't go to an older type once the path writes type arguments.
    fn is_alone(&self) -> bool {
        if self.is_static {
            self.written.contains('<')
        } else {
            !self.owner.has_base()
        }
    }

    /// Whether F# code can use a member of the name here. The getter of `X` is one too.
    fn has(&self, name: &str) -> bool {
        let property = name.strip_prefix("get_").filter(|name| *name == "X");
        let name = property.unwrap_or(name);
        self.visible.iter().any(|(own, ..)| *own == name)
    }

    /// The ways to use `name` that F# accepts, with what follows it in each. An
    /// older or an inherited member can only be read.
    fn ways_to_use(&self, name: &str) -> Vec<(Way, String)> {
        let read = (Way::Read, String::new());
        match self.visible.iter().find(|(own, ..)| *own == name) {
            None => vec![read],
            Some(&(_, accessors, ty)) => {
                let assign = (Way::Assign, format!(" <- {}", ty.value()));
                match accessors {
                    Accessors::Indexer => vec![(Way::Read, "(1)".to_string())],
                    Accessors::Get
                    | Accessors::PrivateSet
                    | Accessors::AutoPrivateSet
                    | Accessors::Event => {
                        vec![read]
                    }
                    Accessors::Set | Accessors::PrivateGet | Accessors::AutoPrivateGet => {
                        vec![assign]
                    }
                    Accessors::Both
                    | Accessors::Auto
                    | Accessors::OnGetter
                    | Accessors::AsStatic
                    | Accessors::OnSetter => vec![read, assign],
                }
            }
        }
    }
}

fn representation(flag: &str) -> String {
    format!("CompilationRepresentation(CompilationRepresentationFlags.{flag})")
}

/// A property that compiles to `compiled`, with the attributes `others` as well.
fn property(
    (name, compiled): (&str, Option<&str>),
    others: &[&str],
    is_static: bool,
    access: &str,
    accessors: Accessors,
    ty: Ty,
) -> String {
    let (mut get, mut set) = (
        format!("get () : {} = {}", ty.name(), ty.value()),
        format!("set (_: {}) = ()", ty.name()),
    );
    let mut all = vec![compiled_name(compiled)];
    match accessors {
        Accessors::OnGetter | Accessors::OnSetter => {
            if let Some(attribute) = all.remove(0) {
                let accessor = match accessors {
                    Accessors::OnGetter => &mut get,
                    _ => &mut set,
                };
                accessor.insert_str(0, &format!("[<{attribute}>] "));
            }
        }
        Accessors::Event => all.push(Some("CLIEvent".to_string())),
        Accessors::AsStatic => all.push(Some(representation("Static"))),
        _ => {}
    }
    all.extend(others.iter().map(|other| Some(other.to_string())));
    let attributes = attributes(&all);
    let (modifier, receiver) = if is_static {
        ("static ", "")
    } else {
        ("", "_.")
    };
    match accessors {
        Accessors::Event => {
            return format!(
                "{attributes}    {modifier}member {access}{receiver}{name} = \
                 (Event<int>()).Publish\n"
            );
        }
        Accessors::Indexer => get = get.replace("get ()", "get (_: int)"),
        _ => {}
    }
    if accessors.is_automatic() {
        let with = match accessors {
            Accessors::AutoPrivateGet => "private get, set",
            Accessors::AutoPrivateSet => "get, private set",
            _ => "get, set",
        };
        let (ty, value) = (ty.name(), ty.value());
        return format!(
            "{attributes}    {modifier}member val {access}{name}: {ty} = {value} with {with}\n"
        );
    }
    let with = match accessors {
        Accessors::Get | Accessors::Indexer => get,
        Accessors::Set => set,
        Accessors::PrivateGet => format!("private {get}\n        and {set}"),
        Accessors::PrivateSet => format!("{get}\n        and private {set}"),
        _ => format!("{get}\n        and {set}"),
    };
    format!("{attributes}    {modifier}member {access}{receiver}{name}\n        with {with}\n")
}

/// A type with one property `O` that compiles to `S`, or one that inherits it.
struct Form {
    /// The type as a program writes it, and what it is.
    written: String,
    what: String,
    is_static: bool,
    /// The type that has the property itself.
    is_owner: bool,
}

/// What can be in front of a property's name.
const PREFIXES: [&str; 7] = ["", "get_", "set_", "add_", "remove_", "raise_", "fire_"];

/// Every name of `O` and `S` with one of these.
fn prefixed() -> impl Iterator<Item = String> {
    (PREFIXES.iter()).flat_map(|prefix| ["O", "S"].map(|name| format!("{prefix}{name}")))
}

/// Write such a property of every form into `library`. Something older has every name
/// too: a type of the same name, the base type, and a module.
fn forms(library: &mut Library) -> Vec<Form> {
    use Accessors::{Auto, Both, Event, Get, Indexer, OnSetter, Set};
    let older = |start: &str| -> String {
        prefixed()
            .map(|name| format!("    {start}{name} () = 4uy\n"))
            .collect()
    };
    let (statics, base, values) = (older("static member "), older("member _."), older("let "));
    write!(
        library.old,
        "type FormBase() =\n{base}module FormValues =\n{values}"
    )
    .unwrap();
    let mut forms = Vec::new();
    for accessors in [Get, Set, Both, Auto, OnSetter, Indexer, Event] {
        // The compiler can make an instance property static. It fails on the reverse, and on
        // an event that would be.
        for (kind, is_static, others) in [
            ("", false, None),
            ("Static", true, None),
            ("AsStatic", false, Some(representation("Static"))),
        ] {
            if others.is_some() && accessors == Event {
                continue;
            }
            let others: Vec<&str> = others.as_deref().into_iter().collect();
            let member = property(("O", Some("S")), &others, is_static, "", accessors, Ty::Int);
            let inherits = if is_static {
                ""
            } else {
                "    inherit Old.FormBase()\n"
            };
            let name = format!("Form{kind}{accessors:?}");
            let mut types = vec![
                ("", "", format!("{inherits}{member}")),
                ("Generic", "<int>", format!("{inherits}{member}")),
                ("Heir", "", format!("    inherit {name}()\n")),
                (
                    "HeirOfGeneric",
                    "",
                    format!("    inherit {name}Generic<int>()\n"),
                ),
            ];
            if is_static && others.is_empty() && accessors != Auto {
                types.push(("Interface", "", member.clone()));
            }
            // One of its cases is null, so its instance properties are static.
            if !is_static && others.is_empty() && ![Auto, Event].contains(&accessors) {
                let cases = format!("    | No{name}\n    | Has{name} of int\n");
                types.push(("OrNull", "", format!("{cases}{member}")));
            }
            for (suffix, argument, body) in types {
                let name = format!("{name}{suffix}");
                let parameter = argument.replace("int", "'a");
                match suffix {
                    "Interface" => writeln!(library.new, "[<Interface>]\ntype {name} ="),
                    "OrNull" => {
                        let flag = representation("UseNullAsTrueValue");
                        writeln!(library.new, "[<{flag}>]\ntype {name} =")
                    }
                    _ => writeln!(library.new, "type {name}{parameter}() ="),
                }
                .unwrap();
                library.new.push_str(&body);
                write!(library.old, "type {name}{parameter}() =\n{statics}").unwrap();
                forms.push(Form {
                    written: format!("{name}{argument}"),
                    what: name,
                    is_static,
                    is_owner: !suffix.starts_with("Heir"),
                });
            }
        }
    }
    forms
}

/// The library of properties, and its types.
fn properties() -> (Library, Vec<Type>) {
    use Accessors::{Event, Get, Indexer, Set};
    let (mut library, mut types) = (Library::default(), Vec::new());
    library.old.push_str("type Base() =\n");
    let of_base = ["O", "P", "S", "R", "get_Z", "A", "B", "get_X", "V", "W"];
    for name in of_base {
        writeln!(library.old, "    member _.{name} = 4uy").unwrap();
    }
    library.declare_older("Old.Base", &of_base);

    library.new.push_str(
        "module Extensions =\n    type System.String with\n        \
         [<CompiledName(\"W\")>]\n        member s.Shout = s\n",
    );

    let mut shapes = Vec::new();
    for names in [
        Names::Alone,
        Names::BothRenamed,
        Names::OneRenamed,
        Names::Swapped,
        Names::LikeAccessor,
        Names::ToAccessor,
        Names::Itself,
        Names::Elsewhere,
    ] {
        for access in ACCESSES {
            for first in Accessors::WRITTEN.into_iter().chain(Accessors::OTHERS) {
                for second in Accessors::WRITTEN {
                    for is_static in [false, true] {
                        for ty in [Ty::Int, Ty::Text] {
                            for reversed in [false, true] {
                                // The two share nothing, so what the second
                                // is doesn't matter to the first.
                                // Everyone can read `V`, to be sure that it
                                // has an answer.
                                if names == Names::Itself && (!access.is_empty() || first == Set) {
                                    continue;
                                }
                                if matches!(
                                    names,
                                    Names::Alone
                                        | Names::LikeAccessor
                                        | Names::ToAccessor
                                        | Names::Itself
                                        | Names::Elsewhere
                                ) && (second != Get || ty != Ty::Int || reversed)
                                {
                                    continue;
                                }
                                // To other libraries this is as private, so one
                                // of each kind will do.
                                let is_plain = second == Get && ty == Ty::Int && !reversed;
                                if access == "internal " && !is_plain {
                                    continue;
                                }
                                let is_other = Accessors::OTHERS.contains(&first);
                                if is_other
                                    && (second != Get || !access.is_empty() && first != Event)
                                {
                                    continue;
                                }
                                // Those of a name that nothing renames have tests
                                // elsewhere.
                                if names == Names::Itself && [Event, Indexer].contains(&first) {
                                    continue;
                                }
                                // The compiler fails on two properties of one name if it makes
                                // only one of them static.
                                let shared = [Names::BothRenamed, Names::OneRenamed];
                                if first == Accessors::AsStatic
                                    && (shared.contains(&names) || names == Names::Itself)
                                {
                                    continue;
                                }
                                let shape = (names, access, first, second, is_static, ty, reversed);
                                shapes.push((Owner::Class, shape));
                                // The kind of owner decides nothing else, so
                                // the others take one of each pair, beside a
                                // getter, and the other accessors with two ways to
                                // share names.
                                let two = [Names::Alone, Names::OneRenamed];
                                if access != "internal "
                                    && second == Get
                                    && reversed != (ty == Ty::Int)
                                    && (!is_other || two.contains(&names))
                                {
                                    for owner in [
                                        Owner::Generic,
                                        Owner::Measured,
                                        Owner::Struct,
                                        Owner::Record,
                                        Owner::Union,
                                        Owner::InModule,
                                        Owner::Augmented,
                                        Owner::Interface,
                                    ] {
                                        if owner == Owner::Interface && !is_static {
                                            continue;
                                        }
                                        // `member val` needs a constructor, and
                                        // can't be in an augmentation (FS0912).
                                        let may_be_automatic =
                                            owner.has_constructor() && owner != Owner::Augmented;
                                        if first.is_automatic() && !may_be_automatic {
                                            continue;
                                        }
                                        shapes.push((owner, shape));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    for (i, (owner, (names, access, first, second, is_static, ty, reversed))) in
        shapes.into_iter().enumerate()
    {
        let (second_name, first_compiled, second_compiled) = names.of();
        let old = "System.Obsolete(\"old\")";
        let mut members = [
            property(
                (names.first(), Some(first_compiled)),
                &[old],
                is_static,
                access,
                first,
                ty,
            ),
            property(
                (second_name, second_compiled),
                &[],
                is_static,
                "",
                second,
                Ty::Text,
            ),
        ];
        if reversed {
            members.reverse();
        }
        let (modifier, receiver) = if is_static {
            ("static ", "")
        } else {
            ("", "_.")
        };
        let members = format!(
            "{}    {modifier}member {receiver}Q = 'q'\n    \
             {modifier}member {receiver}get_R() = 'r'\n",
            members.concat()
        );
        let name = format!("T{i}");
        let members = match owner {
            Owner::InModule => members.replace("CompiledName(\"", "CompiledName(\"\" + \""),
            _ => members,
        };
        let base = if is_static {
            ""
        } else {
            "    inherit Old.Base()\n"
        };
        let (head, parameter, argument) = match owner {
            Owner::Class | Owner::InModule => (format!("() =\n{base}"), "", ""),
            Owner::Generic => (format!("<'a>() =\n{base}"), "<'a>", "<int>"),
            Owner::Measured => (
                "<[<Measure>] 'u>() =\n".to_string(),
                "<[<Measure>] 'u>",
                "<1>",
            ),
            Owner::Struct => (" =\n    val Field: int\n".to_string(), "", ""),
            Owner::Record => (" =\n    { Field: int }\n".to_string(), "", ""),
            Owner::Union => (" =\n    | One\n    | Other\n".to_string(), "", ""),
            Owner::Interface => (" =\n".to_string(), "", ""),
            Owner::Augmented => {
                let base = if is_static { "    class end\n" } else { base };
                (format!("() =\n{base}type {name} with\n"), "", "")
            }
            _ => unreachable!("written below"),
        };
        let attribute = match owner {
            Owner::Struct => "[<Struct>]\n",
            Owner::Interface => "[<Interface>]\n",
            _ => "",
        };
        library.new.push_str(attribute);
        let source = format!("type {name}{head}{members}");
        if matches!(owner, Owner::Class | Owner::Interface) && !reversed {
            let source = source.replace("    inherit Old.Base()\n", "");
            library.unread.push_str(&format!("{attribute}{source}"));
        }
        let name = if owner == Owner::InModule {
            write!(library.new, "module N{i} =\n{}", indented(&source)).unwrap();
            format!("N{i}.{name}")
        } else {
            library.new.push_str(&source);
            name
        };
        let of = format!("New.{name}");
        library.declare(
            &of,
            names.first(),
            Declared {
                ty,
                renamed: names != Names::Itself,
                obsolete: true,
            },
        );
        library.declare(
            &of,
            second_name,
            Declared {
                ty: Ty::Text,
                renamed: second_compiled.is_some(),
                obsolete: false,
            },
        );
        library.declare(
            &of,
            "Q",
            Declared {
                ty: Ty::Char,
                renamed: false,
                obsolete: false,
            },
        );
        let used: Vec<&str> = names.used();
        let mut visible = vec![(second_name, second, Ty::Text), ("Q", Get, Ty::Char)];
        if access.is_empty() {
            visible.push((names.first(), first, ty));
        }
        let mut older = |name: &str, parameter: &str| {
            let (module, name) = name.split_once('.').unwrap_or(("", name));
            let mut source = format!("type {name}{parameter}() =\n");
            for member in names.of_older() {
                writeln!(source, "    static member {member} = 4uy").unwrap();
            }
            if !module.is_empty() {
                source = format!("module {module} =\n{}", indented(&source));
            }
            library.old.push_str(&source);
        };
        older(&name, parameter);
        library.declare_older(&format!("Old.{name}"), &names.of_older());
        // The order of the two decides only what the metadata says of them, so
        // one order will do for what has nothing to do with that.
        let used: Vec<&str> = (used.into_iter())
            .filter(|name| !reversed || !["Q", "R"].contains(name))
            .collect();
        // What a type inherits has nothing to do with the second's accessors, either.
        let heirs: &[Owner] = match owner {
            _ if reversed || second != Get => &[],
            Owner::Class => &[Owner::Heir, Owner::HeirOfUnread],
            Owner::Generic => &[Owner::HeirOfGeneric],
            Owner::InModule => &[Owner::HeirOfInModule],
            Owner::Interface => &[
                Owner::HeirOfInterface,
                Owner::Implementer,
                Owner::HeirOfUnreadInterface,
            ],
            _ => &[],
        };
        for &owner in heirs {
            let (letter, head, base) = match owner {
                Owner::HeirOfInterface => ("J", "", format!("inherit T{i}")),
                Owner::HeirOfUnreadInterface => ("K", "", format!("inherit Unread.T{i}")),
                Owner::Implementer => ("C", "()", format!("interface T{i}")),
                Owner::HeirOfUnread => ("U", "()", format!("inherit Unread.T{i}()")),
                Owner::HeirOfInModule => ("M", "()", format!("inherit N{i}.T{i}()")),
                _ => ("H", "()", format!("inherit T{i}{argument}()")),
            };
            let name = format!("{letter}{i}");
            if head.is_empty() {
                library.new.push_str("[<Interface>]\n");
            }
            writeln!(library.new, "type {name}{head} =\n    {base}").unwrap();
            if owner == Owner::Implementer {
                library.new.push_str(OWN);
                library.declare_own(&format!("New.{name}"));
            }
            if owner == Owner::HeirOfGeneric {
                // No reference in the metadata is to this.
                writeln!(library.new, "type T{i} = T{i}<int>").unwrap();
            }
            writeln!(library.old, "type {name}() =").unwrap();
            for member in names.of_older() {
                writeln!(library.old, "    static member {member} = 4uy").unwrap();
            }
            library.declare_older(&format!("Old.{name}"), &names.of_older());
            // It has no `X` of an interface's.
            let used: Vec<&str> = (used.iter().copied())
                .filter(|&name| owner != Owner::Implementer || name != "X")
                .collect();
            types.push(Type {
                owner,
                is_static,
                written: name.clone(),
                name,
                used: used.clone(),
                visible: match owner {
                    Owner::Implementer => vec![("O", Get, Ty::Char), ("S", Get, Ty::Char)],
                    _ => visible.clone(),
                },
                names,
                is_simple: first == Get && second == Get,
                refused: match owner {
                    Owner::Implementer => vec![],
                    // borzoi can't tell which of the library's names these inherit.
                    Owner::HeirOfUnread | Owner::HeirOfUnreadInterface => (used.iter())
                        .copied()
                        .filter(|name| !["Q", "R", "X"].contains(name))
                        .collect(),
                    _ => names.refused(),
                },
            });
        }
        types.push(Type {
            owner,
            is_static,
            written: format!("{name}{argument}"),
            name,
            used,
            visible,
            names,
            refused: names.refused(),
            is_simple: first == Get && second == Get && !reversed,
        });
    }
    // An instance property that compiles to the name of a static one. F# opens the static one.
    let renamed = property(("O", Some("S")), &[], false, "", Get, Ty::Int);
    writeln!(
        library.new,
        "type Mixed() =\n{renamed}    static member S = \"s\""
    )
    .unwrap();
    library.old.push_str("type Mixed() =\n");
    let used = ["P", "S", "R"];
    for member in used {
        writeln!(library.old, "    static member {member} = 4uy").unwrap();
    }
    library.declare_older("Old.Mixed", &used);
    types.push(Type {
        owner: Owner::Class,
        is_static: true,
        name: "Mixed".to_string(),
        written: "Mixed".to_string(),
        used: used.to_vec(),
        visible: vec![("S", Get, Ty::Text)],
        names: Names::Alone,
        refused: vec!["S"],
        is_simple: true,
    });
    // A type with members of its own by both names, over one that renames a property.
    let renamed = property(("O", Some("S")), &[], false, "", Get, Ty::Int);
    write!(
        library.new,
        "type Over() =\n{renamed}type Near() =\n    inherit Over()\n    \
         member _.O = 'q'\n    member _.S = 'q'\n"
    )
    .unwrap();
    types.push(Type {
        owner: Owner::Heir,
        is_static: false,
        name: "Near".to_string(),
        written: "Near".to_string(),
        used: vec!["O", "S"],
        visible: vec![("O", Get, Ty::Char), ("S", Get, Ty::Char)],
        names: Names::Alone,
        refused: vec!["O", "S"],
        is_simple: true,
    });
    writeln!(library.new, "type Pair() =\n{OWN}type Pair<'a>() =").unwrap();
    let renamed = property(("O", Some("S")), &[], true, "", Get, Ty::Int);
    library.new.push_str(&renamed);
    library.declare_own("New.Pair");
    library.old.push_str("type Pair() =\n");
    for member in ALL {
        writeln!(library.old, "    static member {member} = 4uy").unwrap();
    }
    library.declare_older("Old.Pair", &ALL);
    types.push(Type {
        owner: Owner::Sibling,
        is_static: true,
        name: "Pair".to_string(),
        written: "Pair".to_string(),
        used: ALL.to_vec(),
        visible: vec![("O", Get, Ty::Char), ("S", Get, Ty::Char)],
        names: Names::Alone,
        refused: vec![],
        is_simple: true,
    });
    // The plain one is in an older library, and the newer one's two names are swapped. By
    // path F# takes the newer one, and `open type` the plain one.
    library.declare_own("New.Across");
    write!(library.old, "namespace New\ntype Across() =\n{OWN}").unwrap();
    library.new.push_str("type Across<'a>() =\n");
    for (name, compiled) in [("O", "S"), ("S", "O")] {
        let swapped = property((name, Some(compiled)), &[], true, "", Get, Ty::Int);
        library.new.push_str(&swapped);
    }
    // The base type isn't read, and another library has one of its name.
    library
        .old
        .push_str("namespace Unread\ntype Decoy<'a>() = class end\n");
    let renamed = property(("O", Some("S")), &[], true, "", Get, Ty::Int);
    write!(library.unread, "type Decoy() =\n{renamed}").unwrap();
    library
        .new
        .push_str("type HeirOfDecoy() =\n    inherit Unread.Decoy()\n");
    library.old.push_str("namespace Old\n");
    for (name, owner, visible) in [
        ("Across", Owner::Sibling, vec!["O", "S"]),
        ("HeirOfDecoy", Owner::HeirOfUnread, vec!["O"]),
    ] {
        writeln!(library.old, "type {name}() =").unwrap();
        for member in ALL {
            writeln!(library.old, "    static member {member} = 4uy").unwrap();
        }
        library.declare_older(&format!("Old.{name}"), &ALL);
        types.push(Type {
            owner,
            is_static: true,
            name: name.to_string(),
            written: name.to_string(),
            used: vec!["O", "S"],
            visible: (visible.into_iter().map(|name| (name, Get, Ty::Int))).collect(),
            names: Names::Alone,
            refused: vec!["O", "S"],
            is_simple: true,
        });
    }
    forms(&mut library);
    (library, types)
}

/// One use of a name.
struct Use {
    /// The kind of use, which the counts are by.
    kind: String,
    name: TextRange,
    /// The use with what is in front of the name.
    whole: TextRange,
    /// Whether F# accepts it.
    is_valid: bool,
    /// The older or inherited member of the name, by its full F# name, if there
    /// is one: where a lookup goes that doesn't see that the newer type has the
    /// name too. After an `open`, that is the file's own value instead.
    older: Option<String>,
    /// Whether it is of a property of the newer type that nothing renames, though
    /// another type has such a name for a renamed one.
    is_plain: bool,
    /// Whether borzoi mustn't answer, whatever F# finds.
    is_refused: bool,
    /// Whether borzoi must answer: the name is the file's own value, and nothing that
    /// is opened can hide it.
    is_own: bool,
    /// Whether the type in front of the name must have an answer, as it inherits the
    /// name from a type that borzoi reads, and nothing renames it.
    is_inherited: bool,
}

/// A name of a module or type in front of another name, or of a type that is
/// written as one.
struct Qualifier {
    name: TextRange,
    /// Where the name ends with its type arguments, which is where F# can say
    /// that it ends.
    end: TextSize,
}

/// The program that uses the members, and where.
#[derive(Default)]
struct Program {
    text: String,
    uses: Vec<Use>,
    qualifiers: Vec<Qualifier>,
}

impl Program {
    fn end(&self) -> TextSize {
        TextSize::from(u32::try_from(self.text.len()).expect("a short program"))
    }

    /// Write `path`, a module or a type, each part of which is a [`Qualifier`].
    fn write_path(&mut self, path: &str) {
        for (i, part) in path.split('.').enumerate() {
            if i > 0 {
                self.text.push('.');
            }
            let start = self.end();
            let name = part.split('<').next().expect("a name");
            self.text.push_str(part);
            self.qualifiers.push(Qualifier {
                name: TextRange::at(start, TextSize::of(name)),
                end: self.end(),
            });
        }
    }

    /// Add a declaration that uses `name`, which F# accepts.
    fn add(&mut self, kind: &str, declaration: &str, of: Option<&str>, name: &str, rest: &str) {
        self.text.push_str(declaration);
        let start = self.end();
        if let Some(of) = of {
            self.write_path(of);
            self.text.push('.');
        }
        let name = {
            let start = self.end();
            self.text.push_str(name);
            TextRange::new(start, self.end())
        };
        self.text.push_str(rest);
        self.text.push('\n');
        self.uses.push(Use {
            kind: kind.to_string(),
            name,
            whole: TextRange::new(start, name.end()),
            is_valid: true,
            older: None,
            is_plain: false,
            is_refused: false,
            is_own: false,
            is_inherited: false,
        });
    }
}

/// The uses of `Q` and `R`, by kind: how many borzoi answers, and how many there
/// are.
type Counts = BTreeMap<String, (usize, usize)>;

/// The full names of the members that the reader has.
fn members_of(view: &Ecma335Assembly) -> BTreeSet<String> {
    fn walk(entity: &Entity, path: &str, out: &mut BTreeSet<String>) {
        let path = format!("{path}.{}", entity.name);
        for m in &entity.members {
            let name = match m {
                Member::Property(p) => &p.name,
                Member::Field(f) => &f.name,
                Member::Method(m) => m.source_name.as_ref().unwrap_or(&m.name),
                Member::Event(e) => &e.name,
            };
            out.insert(format!("{path}.{name}"));
        }
        for nested in &entity.nested_types {
            walk(nested, &path, out);
        }
    }
    let mut out = BTreeSet::new();
    for entity in view.enumerate_type_defs().expect("read the types") {
        walk(&entity, &entity.namespace.join("."), &mut out);
    }
    out
}

/// Compare borzoi's answers for `program` with F#'s. Returns the wrong ones and
/// the counts for `Q` and `R`.
/// What F# and borzoi say of a program over the libraries.
struct Checked {
    env: AssemblyEnv,
    graded: GradedProject,
    inferred: InferredFile,
    /// What is wrong with the program as a whole: a binder that borzoi misses, and an
    /// error that F# reports for no file.
    wrong: Vec<String>,
}

/// Check `text` over `dll`, one of the newer libraries of `built`.
fn check(text: &str, sites: &[Site], dll: &Path, built: &OverAnOlderLibrary) -> Checked {
    let refs: Vec<&Path> = [built.older.as_path(), dll]
        .into_iter()
        .chain(built.unread.as_deref())
        .collect();
    let system_runtime = ensure_system_runtime_dll();
    let netstandard = system_runtime.with_file_name("netstandard.dll");
    let bytes = [&system_runtime, &netstandard, &built.older, dll]
        .map(|path: &Path| std::fs::read(path).expect("read a library"));
    let views: Vec<Ecma335Assembly> = (bytes.iter().map(Vec::as_slice))
        .chain([fsharp_core_bytes()])
        .map(|bytes| Ecma335Assembly::parse(bytes).expect("parse a library"))
        .collect();
    let env = AssemblyEnv::from_views(&views).expect("read the libraries");
    let files = [("Use.fs", text.to_string())];
    let graded = grade_project_with_refs("renamed_members", &files, sites, &[], &env, &refs);
    // Inference resolves the members of instances.
    let file = ImplFile::cast(parse(text).root).expect("an implementation file");
    let resolved = graded.proj.file(0);
    let inferred = infer_file(&file, resolved, &env, &PrecedingTypes::default());
    let missed = graded.completeness_failures.iter();
    let wrong = missed.chain(&graded.project_errors).cloned().collect();
    Checked {
        env,
        graded,
        inferred,
        wrong,
    }
}

fn grade(
    program: &Program,
    dll: &Path,
    built: &OverAnOlderLibrary,
    library: &Library,
) -> (Vec<String>, Counts) {
    // A use can go wrong only if borzoi knows the older member too.
    let older = std::fs::read(&built.older).expect("read a library");
    let read = members_of(&Ecma335Assembly::parse(&older).expect("parse a library"));
    for name in library.declared.keys().filter(|n| n.starts_with("Old.")) {
        assert!(read.contains(name), "the reader lacks `{name}`");
    }

    let text = &program.text;
    let refused: Vec<&Use> = program.uses.iter().filter(|u| u.is_refused).collect();
    let ends: Vec<usize> = text.match_indices('\n').map(|(at, _)| at).collect();
    let line_of = |at: usize| ends.partition_point(|end| *end < at);
    let lines: Vec<&str> = text.lines().collect();
    let sites: Vec<Site> = (program.uses.iter())
        .map(|u| Site {
            file: 0,
            range: u.whole,
            label: format!(
                "{}: `{}` in `{}`",
                u.kind,
                &text[u.name],
                lines[line_of(u.name.start().into())]
            ),
        })
        .collect();
    let Checked {
        env,
        graded,
        inferred,
        mut wrong,
    } = check(text, &sites, dll, built);
    let (resolved, mut counts) = (graded.proj.file(0), Counts::new());
    // The program is one that F# accepts, but for the uses that say otherwise.
    let expected: BTreeSet<usize> = (program.uses.iter())
        .filter(|u| !u.is_valid)
        .map(|u| line_of(u.name.start().into()))
        .collect();
    for (_, start, _, number) in &graded.errors {
        let line = line_of(*start);
        if !expected.contains(&line) {
            wrong.push(format!("F# rejects `{}`: FS{number:04}", lines[line]));
        }
    }

    // At a module that two namespaces have, F# names both. Two types, or a type and a module,
    // can have one full name, so the assembly, the kind and the type parameters count too.
    type Front = (String, Option<String>, &'static str, Option<usize>);
    let mut named: BTreeMap<usize, BTreeSet<Front>> = BTreeMap::new();
    for u in &graded.uses[0].uses {
        let (kind, arity) = match u.kind.as_deref() {
            Some("type") => ("type", u.generic_arity),
            Some("module") => ("module", Some(0)),
            _ => continue,
        };
        if let (None, Some(full)) = (&u.decl, &u.full_name) {
            let front = (full.clone(), u.assembly.clone(), kind, arity);
            named.entry(u.end).or_default().insert(front);
        }
    }
    // The type in front of an inherited name.
    for u in program.uses.iter().filter(|u| u.is_inherited) {
        let front = program
            .qualifiers
            .partition_point(|q| q.end < u.name.start());
        let front = &program.qualifiers[front - 1];
        assert!(u.whole.contains_range(front.name));
        if matches!(
            resolved.resolution_at(front.name),
            None | Some(Resolution::Deferred(_))
        ) {
            wrong.push(format!(
                "`{}` in `{}` must have an answer",
                &text[front.name],
                lines[line_of(u.name.start().into())]
            ));
        }
    }
    // F# can go to an older type or module of the name for the member.
    let mut answered = 0;
    for q in &program.qualifiers {
        let ours = match resolved.resolution_at(q.name) {
            None | Some(Resolution::Deferred(_)) => continue,
            Some(Resolution::Entity(handle)) => {
                let entity = env.entity(handle);
                let kind = if env.is_module(handle) {
                    "module"
                } else {
                    "type"
                };
                // The metadata leaves out a parameter that is a unit of measure, here `<1>`.
                let has_measure = text[usize::from(q.name.end())..].starts_with("<1>");
                let arity = entity.generic_parameters.len() + usize::from(has_measure);
                let assembly = entity.assembly.name.clone();
                (
                    env.entity_full_name(handle),
                    Some(assembly),
                    kind,
                    Some(arity),
                )
            }
            Some(other) => (format!("{other:?}"), None, "", None),
        };
        answered += 1;
        let next = refused.partition_point(|u| u.whole.end() < q.end);
        // F# goes to no older type once the path writes type arguments.
        if let Some(u) = (refused.get(next))
            .filter(|u| u.whole.contains_range(q.name) && !text[u.whole].contains('<'))
        {
            wrong.push(format!(
                "`{}` in `{}` must have no answer, and has {ours:?}",
                &text[q.name],
                lines[line_of(u.name.start().into())]
            ));
        }
        let fsharps = [q.name.end(), q.end]
            .into_iter()
            .find_map(|end| named.get(&usize::from(end)));
        if fsharps.is_none_or(|all| !all.contains(&ours)) {
            wrong.push(format!(
                "`{}` in `{}`: {ours:?}, F#'s {fsharps:?}",
                &text[q.name],
                lines[line_of(q.name.start().into())]
            ));
        }
    }
    // The rest are mostly in front of a renamed name.
    assert!(
        answered * 3 > program.qualifiers.len(),
        "only {answered} of {} qualifiers have an answer",
        program.qualifiers.len()
    );

    // How many uses have an older member that isn't what F# finds.
    let mut can_go_wrong = 0;
    for (u, g) in program.uses.iter().zip(&graded.sites) {
        if u.is_valid != g.errors.is_empty() {
            wrong.push(format!("{}: F#'s errors are {:?}", g.label, g.errors));
        }
        let fsharps = (g.record_use.as_ref())
            .filter(|found| found.decl.is_none())
            .and_then(|found| found.full_name.as_deref());
        can_go_wrong += usize::from(
            (u.older.as_ref()).is_some_and(|o| read.contains(o) && fsharps != Some(o.as_str())),
        );
        let refuse = |ours: &dyn std::fmt::Debug| {
            (u.is_refused).then(|| format!("{} must have no answer, and has {ours:?}", g.label))
        };
        if u.is_own && g.ours == OurVerdict::Declined {
            wrong.push(format!("{} must have an answer", g.label));
        }
        // Where borzoi says what a dotted name is: over the whole of it, at its
        // last part, or by the type of what is in front.
        let ours = match g.ours {
            OurVerdict::Declined => resolved
                .resolution_at(u.name)
                .filter(|ours| !matches!(ours, Resolution::Deferred(_)))
                .or_else(|| inferred.member_resolution_at(u.name)),
            OurVerdict::Assembly(ours) => Some(ours),
            OurVerdict::Committed(file, range) => {
                wrong.extend(refuse(&range));
                if g.record != Some((file, range)) {
                    wrong.push(format!("{}: {range:?}, F#'s {:?}", g.label, g.record_use));
                }
                count(&mut counts, u, &text[u.name], true);
                continue;
            }
        };
        count(&mut counts, u, &text[u.name], ours.is_some());
        wrong.extend(ours.as_ref().and_then(|ours| refuse(ours)));
        match ours {
            None | Some(Resolution::Deferred(_)) => {}
            Some(Resolution::Member { parent, idx }) => {
                let found = format!(
                    "{}.{}",
                    env.entity_full_name(parent),
                    env.member_display_name(parent, idx)
                );
                let (ty, obsolete): (_, Option<&Obsolete>) = match env.member_at(parent, idx) {
                    Member::Property(p) => (&p.ty, p.obsolete.as_ref()),
                    Member::Field(f) => (&f.ty, f.obsolete.as_ref()),
                    Member::Method(m) => (&m.signature.return_type, m.obsolete.as_ref()),
                    Member::Event(_) => {
                        wrong.push(format!("{}: an event, F#'s {fsharps:?}", g.label));
                        continue;
                    }
                };
                let assembly = g.record_use.as_ref().and_then(|u| u.assembly.as_deref());
                let is_right = fsharps == Some(found.as_str())
                    && assembly == Some(env.entity(parent).assembly.name.as_str())
                    && library.declared.get(&found).is_some_and(|d| {
                        !d.renamed && d.ty.matches(ty) && d.obsolete == obsolete.is_some()
                    });
                if !is_right {
                    wrong.push(format!(
                        "{}: `{found}` with {ty:?}, {obsolete:?}, F#'s {fsharps:?}",
                        g.label
                    ));
                }
            }
            Some(other) => wrong.push(format!("{}: {other:?}, F#'s {fsharps:?}", g.label)),
        }
    }
    assert!(
        can_go_wrong * 7 > program.uses.len(),
        "only {can_go_wrong} of {} uses can go wrong",
        program.uses.len()
    );
    (wrong, counts)
}

/// Count a use of `name` if nothing renames it there and borzoi may answer.
fn count(counts: &mut Counts, u: &Use, name: &str, is_answered: bool) {
    if u.is_refused {
        return;
    }
    let name = match name {
        "R" => name,
        _ if name == "Q" || u.is_plain => "Q",
        _ => return,
    };
    let count = counts.entry(format!("{} {name}", u.kind)).or_default();
    count.0 += usize::from(is_answered);
    count.1 += 1;
}

/// `unanswered` is the kinds of use for which borzoi never answers for `Q` or
/// `R`. It answers for every other one.
fn assert_right(
    (wrong, counts): (Vec<String>, Counts),
    unanswered: &[&str],
    dll: &Path,
    uses: usize,
) {
    let some: Vec<&str> = wrong.iter().map(String::as_str).take(60).collect();
    assert!(
        wrong.is_empty(),
        "{} wrong of {uses} uses of {}:\n{}",
        wrong.len(),
        dll.display(),
        some.join("\n")
    );
    let none: Vec<&str> = counts
        .iter()
        .filter(|(kind, (answered, all))| {
            assert!(*answered == 0 || answered == all, "{counts:#?}");
            *answered == 0 && !kind.starts_with("assign instance of ")
        })
        .map(|(kind, _)| kind.as_str())
        .collect();
    assert_eq!(none, unanswered, "{}", dll.display());
}

/// These have no answer in a library where nothing is renamed either: a member
/// of a generic type, one of a type in a module that an older namespace has too,
/// unless the type is opened, and a static that a type inherits. Nor has any
/// property of an instance that is assigned to.
const UNANSWERED: [&str; 45] = [
    "assign by the whole path of Generic Q",
    "assign by the whole path of HeirOfGeneric Q",
    "assign by the whole path of HeirOfInModule Q",
    "assign by the whole path of HeirOfInterface Q",
    "assign by the whole path of Measured Q",
    "assign opened Generic Q",
    "assign opened Measured Q",
    "assign static of Generic Q",
    "assign static of Heir Q",
    "assign static of HeirOfGeneric Q",
    "assign static of HeirOfInModule Q",
    "assign static of HeirOfInterface Q",
    "assign static of InModule Q",
    "assign static of Measured Q",
    "read by the whole path of Generic Q",
    "read by the whole path of HeirOfGeneric Q",
    "read by the whole path of HeirOfInModule Q",
    "read by the whole path of HeirOfInterface Q",
    "read by the whole path of HeirOfUnread Q",
    "read by the whole path of HeirOfUnreadInterface Q",
    "read by the whole path of Measured Q",
    "read instance of Generic Q",
    "read instance of Generic R",
    "read instance of HeirOfGeneric Q",
    "read instance of HeirOfGeneric R",
    "read instance of HeirOfInModule Q",
    "read instance of HeirOfInModule R",
    "read instance of HeirOfUnread Q",
    "read instance of InModule Q",
    "read instance of InModule R",
    "read instance of Measured Q",
    "read opened Generic Q",
    "read opened Generic R",
    "read opened Measured Q",
    "read opened Measured R",
    "read static of Generic Q",
    "read static of Heir Q",
    "read static of HeirOfGeneric Q",
    "read static of HeirOfInModule Q",
    "read static of HeirOfInterface Q",
    "read static of HeirOfUnread Q",
    "read static of HeirOfUnreadInterface Q",
    "read static of InModule Q",
    "read static of InModule R",
    "read static of Measured Q",
];

/// The libraries of [`properties`], built once.
fn built() -> &'static OverAnOlderLibrary {
    static BUILT: OnceLock<OverAnOlderLibrary> = OnceLock::new();
    BUILT.get_or_init(|| (properties().0).build("renamed_properties_env", "Properties"))
}

/// The program that uses the names of `types`.
fn program(types: &[Type]) -> Program {
    let mut program = Program::default();
    program.text.push_str("module Use\nopen Old\nopen New\n");
    for (i, ty) in types.iter().enumerate() {
        for &name in &ty.used {
            // At a name that an interface lacks, or a type with a base type that is
            // generic, in a module or not read, borzoi stays with the newer type. That has
            // nothing to do with a rename.
            let stays = [
                Owner::Interface,
                Owner::HeirOfInterface,
                Owner::HeirOfGeneric,
                Owner::HeirOfInModule,
                Owner::HeirOfUnread,
                Owner::HeirOfUnreadInterface,
            ];
            if ty.is_static
                && stays.contains(&ty.owner)
                && !ty.has(name)
                && !ty.refused.contains(&name)
            {
                continue;
            }
            // F# finds nothing older or inherited there, and rejects a name
            // that the type lacks. With `R`, that has nothing to do with a
            // rename.
            let is_alone = ty.is_alone();
            if is_alone && name == "R" {
                continue;
            }
            for (access, rest) in ty.ways_to_use(name) {
                let (kind, owner) = (access.describe(), ty.owner);
                let suffix = format!("{i}{name}{access:?}");
                if ty.is_static {
                    let kind = format!("{kind} static of {owner:?}");
                    let head = format!("let u{suffix} () = ");
                    program.add(&kind, &head, Some(&ty.written), name, &rest);
                    let is_plain = ty.is_plain(name) && owner != Owner::Sibling;
                    program.uses.last_mut().expect("a use").is_plain = is_plain;
                    let last = program.uses.last_mut().expect("a use");
                    last.is_valid = !is_alone || ty.has(name);
                    last.is_refused = ty.refused.contains(&name);
                    last.is_inherited = ty.is_static
                        && ty.has(name)
                        && !last.is_refused
                        && ty.owner.inherits_what_is_read();
                    last.older = (!is_alone).then(|| {
                        if ty.is_static {
                            format!("Old.{}.{name}", ty.name)
                        } else {
                            format!("Old.Base.{name}")
                        }
                    });
                    // By its whole path, nothing older is in the way.
                    if ![Owner::Class, Owner::Heir].contains(&owner) && ty.has(name) {
                        let kind = format!("{} by the whole path of {owner:?}", access.describe());
                        let path = format!("New.{}", ty.written);
                        let head = format!("let w{suffix} () = ");
                        program.add(&kind, &head, Some(&path), name, &rest);
                        let last = program.uses.last_mut().expect("a use");
                        last.is_plain = is_plain;
                        last.is_refused = ty.refused.contains(&name);
                    }
                } else {
                    // F# sets a property of a struct only where it can change.
                    let (open, close) = match (owner, access) {
                        (Owner::Struct, Way::Assign) => ("byref<", ">"),
                        _ => ("", ""),
                    };
                    write!(program.text, "let u{suffix} (x: {open}").unwrap();
                    program.write_path(&ty.written);
                    let kind = format!("{kind} instance of {owner:?}");
                    program.add(&kind, &format!("{close}) = x."), None, name, &rest);
                    program.uses.last_mut().expect("a use").is_plain = ty.is_plain(name);
                    let last = program.uses.last_mut().expect("a use");
                    // With the `x.`, as F# has it.
                    last.whole =
                        TextRange::new(last.name.start() - TextSize::of("x."), last.name.end());
                    last.is_valid = !is_alone || ty.has(name);
                    last.is_refused = ty.refused.contains(&name);
                    last.is_inherited = ty.is_static
                        && ty.has(name)
                        && !last.is_refused
                        && ty.owner.inherits_what_is_read();
                    last.older = (!is_alone).then(|| {
                        if ty.is_static {
                            format!("Old.{}.{name}", ty.name)
                        } else {
                            format!("Old.Base.{name}")
                        }
                    });
                }
            }
        }
    }
    // Instance members have no place after an `open type`, so a few will do.
    let opened = types
        .iter()
        .filter(|ty| ty.is_static || ty.is_simple && ty.owner == Owner::Class);
    for ty in opened {
        writeln!(program.text, "module Open{} =", ty.name.replace('.', "_")).unwrap();
        for name in &ty.used {
            writeln!(program.text, "    let {name} = 4uy").unwrap();
        }
        program.text.push_str("    open type New.");
        program.write_path(&ty.written);
        program.text.push('\n');
        for &name in &ty.used {
            let ways = match ty.owner {
                // The name is still the module's own.
                owner if owner.only_inherits() || !ty.is_static => {
                    vec![(Way::Read, String::new())]
                }
                _ => ty.ways_to_use(name),
            };
            for (access, rest) in ways {
                let of = if ty.is_static { "" } else { " of instances" };
                let kind = format!("{} opened {:?}{of}", access.describe(), ty.owner);
                let head = format!("    let use{name}{access:?} () = ");
                program.add(&kind, &head, None, name, &rest);
                let last = program.uses.last_mut().expect("a use");
                last.is_plain = ty.is_plain(name);
                last.is_own = !ty.is_static || ty.owner.only_inherits();
                last.is_refused = ty.is_static
                    && !ty.owner.only_inherits()
                    && ty.refused.contains(&name)
                    && ty.owner != Owner::Sibling;
            }
        }
    }
    program
}

#[test]
fn a_renamed_property_gets_no_answer() {
    let (library, types) = properties();
    let program = program(&types);
    let built = built();
    for dll in &built.newer {
        let graded = grade(&program, dll, built, &library);
        assert_right(graded, &UNANSWERED, dll, program.uses.len());
    }
}

/// What the reader can have of a renamed property.
#[derive(Clone, Copy, Debug)]
enum Changed {
    /// Another type and attributes.
    Nonsense,
    /// An instance property for a static one, and the other way round.
    Staticness,
    /// Nothing: its names are free.
    Gone,
    /// A method in its place.
    Method,
    /// A property by each of its type's renamed names.
    Everything,
}

/// Change the renamed properties and events of `entity` and its nested types.
fn change(entity: &mut Entity, how: Changed) {
    let renamed = entity.renamed_properties.clone();
    let method = (entity.members.iter()).find(|m| matches!(m, Member::Method(_)));
    let method = method.cloned();
    for member in &mut entity.members {
        let (name, is_static) = match member {
            Member::Property(p) => (&p.name, p.is_static),
            Member::Event(e) => (&e.name, e.is_static),
            Member::Method(_) | Member::Field(_) => continue,
        };
        if !(renamed.iter()).any(|p| p.name == *name && p.is_static == is_static) {
            continue;
        }
        match (how, member) {
            (Changed::Nonsense, Member::Property(p)) => {
                p.ty = TypeRef::Primitive(Primitive::UIntPtr);
                p.obsolete = Some(Obsolete {
                    message: None,
                    is_error: true,
                });
            }
            (Changed::Staticness, Member::Property(p)) => p.is_static ^= true,
            (Changed::Gone, Member::Property(p)) => p.name = "Nothing".to_string(),
            (Changed::Gone, Member::Event(e)) => e.name = "Nothing".to_string(),
            (Changed::Method, member) => {
                let Some(Member::Method(mut m)) = method.clone() else {
                    continue;
                };
                m.name.clone_from(name_of(member));
                *member = Member::Method(m);
            }
            _ => {}
        }
    }
    if let Changed::Everything = how {
        let property = (entity.members.iter()).find(|m| matches!(m, Member::Property(_)));
        if let Some(Member::Property(p)) = property.cloned() {
            entity.members.extend(renamed.into_iter().map(|renamed| {
                let mut p = p.clone();
                p.name = renamed.name;
                Member::Property(p)
            }));
        }
    }
    for nested in &mut entity.nested_types {
        change(nested, how);
    }
}

fn name_of(member: &Member) -> &String {
    match member {
        Member::Property(p) => &p.name,
        Member::Event(e) => &e.name,
        Member::Method(m) => &m.name,
        Member::Field(f) => &f.name,
    }
}

fn env_of(libraries: &[Vec<Entity>]) -> AssemblyEnv {
    let assemblies = (libraries.iter().enumerate())
        .map(|(i, roots)| {
            let path = PathBuf::from(format!("{i}.dll"));
            let visibility = AbbreviationVisibility::Modelled;
            (path, roots.clone(), visibility, vec![])
        })
        .collect();
    AssemblyEnv::from_synthetic_assemblies(assemblies)
}

/// The names that the library's members have.
const NAMES: [&str; 16] = [
    "O", "P", "S", "Q", "R", "A", "B", "V", "W", "X", "get_X", "get_Z", "get_O", "set_O", "get_S",
    "set_S",
];

/// FSharp.Core, the runtime's types, the older library and the newer one.
fn libraries() -> Vec<Vec<Entity>> {
    let read = |bytes: &[u8]| {
        let view = Ecma335Assembly::parse(bytes).expect("parse a library");
        view.enumerate_type_defs().expect("read the types")
    };
    let read_file = |path: &Path| read(&std::fs::read(path).expect("read a library"));
    let built = built();
    vec![
        read(fsharp_core_bytes()),
        read_file(&ensure_system_runtime_dll()),
        read_file(&built.older),
        read_file(&built.newer[0]),
    ]
}

/// Everything that is said of `text`, and of every member name of every type, where
/// `libraries` are read.
fn said(text: &str, libraries: &[Vec<Entity>]) -> BTreeMap<String, String> {
    let env = env_of(libraries);
    let parsed = parse(text);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).expect("an implementation file");
    let resolved = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
    let inferred = infer_file(&file, &resolved, &env, &PrecedingTypes::default());

    let mut out = BTreeMap::new();
    let ends: Vec<usize> = text.match_indices('\n').map(|(at, _)| at).collect();
    let lines: Vec<&str> = text.lines().collect();
    let mut say = |what: &str, at: TextRange, said: String| {
        let line = ends.partition_point(|end| *end < usize::from(at.start()));
        let here = format!("{what} of `{}` in `{}` at {at:?}", &text[at], lines[line]);
        out.insert(here, said);
    };
    for (&at, resolution) in resolved.resolutions() {
        say("what", at, format!("{resolution:?}"));
    }
    for (&at, resolution) in inferred.member_resolutions() {
        say("member", at, format!("{resolution:?}"));
    }
    for (&at, ty) in inferred.types() {
        say("type", at, ty.render(&env));
    }
    for (at, ty) in inferred.receiver_types() {
        say("receiver", at, ty.render(&env));
    }
    for (&def, ty) in inferred.def_types() {
        say("definition", resolved.def(def).range, ty.render(&env));
    }
    for entity in libraries.iter().flatten() {
        let Some(handle) = env.lookup_type(&entity.namespace, &entity.name, 0) else {
            continue;
        };
        let names = env.public_instance_member_names(handle);
        let known: BTreeSet<&str> = names.into_iter().filter(|n| *n != "Nothing").collect();
        for name in NAMES {
            out.insert(
                format!("{}.{name}", env.entity_full_name(handle)),
                format!(
                    "{:?} {:?} {:?} {}",
                    env.static_lookup(handle, name),
                    env.instance_data_member(handle, name),
                    env.instance_method(handle, name),
                    known.contains(name),
                ),
            );
        }
    }
    out
}

/// Whatever the reader has of a renamed property, nothing that is said depends on it. So
/// no reader of a type's members forgets that the name has no answer.
#[test]
fn nothing_reads_a_renamed_property() {
    let (_, mut types) = properties();
    types.retain(|ty| ty.is_simple);
    let mut text = program(&types).text;
    for (i, ty) in types.iter().enumerate() {
        let of = &ty.written;
        for name in &ty.used {
            for (j, body) in [
                format!("{of}.{name}.Length"),
                format!("{of}.{name}.{name}"),
                format!("{of}.{name}(1)"),
                format!("{of}.{name}.Add(1)"),
                format!("let y = {of}.{name} in y"),
                format!("{of}({name} = 1)"),
                format!("{of}().{name}"),
                format!("match 1 with {of}.{name} -> 1 | _ -> 2"),
                format!("nameof {of}.{name}"),
                format!("[1] |> List.map {of}.{name}"),
                format!("fun (x: {of}) -> x.{name}.Length"),
                format!("fun (x: {of}) -> x.{name}(1)"),
                format!("fun (x: {of}) -> {{ x with {name} = 1 }}"),
                format!("fun (x: {of}) -> (let y = x.{name} in y)"),
                format!("fun (x: {of}) -> [x] |> List.map _.{name}"),
                format!("{{ new {of}() with member x.ToString() = string x.{name} }}"),
            ]
            .iter()
            .enumerate()
            {
                writeln!(text, "let more{i}{name}{j} () = {body}").unwrap();
            }
        }
        writeln!(text, "type Own{i}() =\n    inherit {of}()").unwrap();
        for name in &ty.used {
            writeln!(text, "    member this.Of{name} = this.{name}").unwrap();
            writeln!(text, "    member _.Base{name} = base.{name}").unwrap();
        }
        for name in &ty.used {
            writeln!(text, "let own{i}{name} () = Own{i}.{name}").unwrap();
            writeln!(text, "let new{i}{name} () = Own{i}().{name}").unwrap();
        }
        writeln!(text, "type Short{i} = {of}").unwrap();
        for name in &ty.used {
            writeln!(text, "let short{i}{name} () = Short{i}.{name}").unwrap();
        }
    }
    let mut libraries = libraries();
    let before = said(&text, &libraries);
    let newer = libraries.pop().expect("the newer library");
    for how in [
        Changed::Nonsense,
        Changed::Staticness,
        Changed::Gone,
        Changed::Method,
        Changed::Everything,
    ] {
        let mut changed = newer.clone();
        for entity in &mut changed {
            change(entity, how);
        }
        assert_ne!(changed, newer, "{how:?}");
        libraries.push(changed);
        let after = said(&text, &libraries);
        libraries.pop();
        let places: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
        let moved: Vec<String> = (places.into_iter())
            .filter(|place| before.get(*place) != after.get(*place))
            // `open type` doubts a static member of a renamed name, whatever is renamed. So a
            // use after one, in a module `Open…`, can lose its answer.
            .filter(|place| {
                let is_gone = (after.get(*place)).is_none_or(|s| s.starts_with("Deferred("));
                let is_after_open = place.contains("in `    let use");
                !(matches!(how, Changed::Staticness) && is_after_open && is_gone)
            })
            .map(|at| format!("{at}: {:?}, {:?}", before.get(at), after.get(at)))
            .collect();
        assert!(
            moved.is_empty(),
            "{how:?}: {} of {} depend on a renamed property:\n{}",
            moved.len(),
            before.len(),
            moved[..moved.len().min(40)].join("\n")
        );
    }
}

/// Each way to look a name up on a type refuses a renamed one, or none does. Where none
/// does, each has what it has without any renamed property.
#[test]
fn all_lookups_refuse_a_name_or_none_does() {
    fn forget(entity: &mut Entity) {
        entity.renamed_properties.clear();
        entity.nested_types.iter_mut().for_each(forget);
    }
    let libraries = libraries();
    let mut without = libraries.clone();
    without.iter_mut().flatten().for_each(forget);
    let (env, without) = (env_of(&libraries), env_of(&without));
    let (mut refused, mut answered) = (0, 0);
    for entity in libraries.iter().flatten() {
        let arity = entity.generic_parameters.len();
        let Some(handle) = env.lookup_type(&entity.namespace, &entity.name, arity) else {
            continue;
        };
        for name in NAMES {
            let all = |env: &AssemblyEnv| {
                let found = [
                    format!("{:?}", env.instance_data_member(handle, name)),
                    format!("{:?}", env.instance_method(handle, name)),
                    format!("{:?}", env.instance_method_group(handle, name)),
                    format!("{:?}", env.static_method_group(handle, name)),
                ];
                let is_offered = env.public_instance_member_names(handle).contains(&name);
                (env.static_lookup(handle, name), found, is_offered)
            };
            let here = format!("{}.{name}", env.entity_full_name(handle));
            let (by_path, found, is_offered) = all(&env);
            if by_path == StaticLookup::Refused {
                assert!(found.iter().all(|f| f == "None"), "{here}: {found:?}");
                assert!(!is_offered, "{here}");
                refused += 1;
            } else {
                assert_eq!((by_path, found, is_offered), all(&without), "{here}");
                answered += 1;
            }
        }
    }
    assert!(
        refused > 5000 && answered > 5000,
        "{refused} and {answered}"
    );
}

/// F# finds a renamed property by its F# name and by its accessors, and by nothing else
/// that we don't refuse. Here it says which of all the names it finds, in each form of a
/// property.
#[test]
fn every_name_that_finds_a_renamed_property_is_refused() {
    let built = built();
    let forms = forms(&mut Library::default());
    let mut file = FileBuilder::new(0);
    file.line("module Use\nopen Old\nopen New");
    let (mut sites, mut of_site) = (Vec::new(), Vec::new());
    for (i, form) in forms.iter().enumerate() {
        let what = &form.what;
        for name in prefixed() {
            of_site.push((form, name.clone(), false));
            let label = format!("{name} of {what}");
            let written = &form.written;
            let (line, path) = if form.is_static {
                let path = format!("{written}.{name}");
                (format!("let u{i}{name} () = {path}"), path)
            } else {
                let path = format!("x.{name}");
                (format!("let u{i}{name} (x: {written}) = {path}"), path)
            };
            file.probe(&line, &path, label, &mut sites);
        }
        // After `open type`, F# goes to something older for a name that it doesn't find.
        file.line(&format!("module Open{i} =\n    open Old.FormValues"));
        file.line(&format!("    open type New.{}", form.written));
        for name in prefixed() {
            of_site.push((form, name.clone(), true));
            let label = format!("{name} after `open type` {what}");
            let line = format!("    let u{name} () = {name}");
            file.probe(&line, &name, label, &mut sites);
        }
    }
    let (mut wrong, mut found) = (Vec::new(), BTreeMap::<&str, BTreeSet<&str>>::new());
    for dll in &built.newer {
        let checked = check(&file.text, &sites, dll, built);
        let (env, graded, inferred) = (checked.env, checked.graded, checked.inferred);
        wrong.extend(checked.wrong);
        for ((site, g), (form, name, is_opened)) in sites.iter().zip(&graded.sites).zip(&of_site) {
            let fsharps = g.record_use.as_ref().and_then(|u| u.full_name.as_deref());
            let is_renamed = fsharps.is_some_and(|full| full.starts_with("New."));
            if is_renamed {
                found.entry(name).or_default().insert(&form.what);
            }
            let end = TextRange::new(
                site.range.end() - TextSize::of(name.as_str()),
                site.range.end(),
            );
            let ours = match &g.ours {
                OurVerdict::Declined => inferred.member_resolutions().get(&end).copied(),
                OurVerdict::Assembly(resolution) => Some(*resolution),
                OurVerdict::Committed(..) => panic!("{}: a declaration of the program", g.label),
            };
            let ours = match ours {
                None | Some(Resolution::Deferred(_)) => None,
                Some(Resolution::Member { parent, idx }) => {
                    let member = env.member_display_name(parent, idx);
                    Some(format!("{}.{member}", env.entity_full_name(parent)))
                }
                Some(other) => Some(format!("{other:?}")),
            };
            // `open type` brings no instance property, so the name is the older one's. Of a
            // generic type we don't say what it brings, or of a member that the reader skips.
            let must_answer = *is_opened && !form.is_static && !form.written.contains('<') && {
                let handle = env.lookup_type(&["New".to_string()], &form.what, 0);
                let skipped = &env.entity(handle.expect("the type")).skipped_members;
                !skipped.iter().any(|member| member.name == *name)
            };
            if (ours.is_some() || must_answer) && (is_renamed || ours.as_deref() != fsharps) {
                wrong.push(format!("{}: {ours:?}, F#'s {fsharps:?}", g.label));
            }
        }
        // What F# finds on the type itself is in the list.
        for (g, (form, name, _)) in graded.sites.iter().zip(&of_site) {
            let fsharps = g.record_use.as_ref().and_then(|u| u.full_name.as_deref());
            if !form.is_owner || !fsharps.is_some_and(|full| full.starts_with("New.")) {
                continue;
            }
            let arity = usize::from(form.written.contains('<'));
            let handle = env.lookup_type(&["New".to_string()], &form.what, arity);
            let entity = env.entity(handle.expect("the type"));
            let mut listed = entity.renamed_properties.iter();
            if !listed.any(|p| p.name == *name && p.is_static == form.is_static) {
                wrong.push(format!("{}: not in the list, and {fsharps:?}", g.label));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong[..wrong.len().min(40)].join("\n")
    );
    let by: Vec<(&str, usize)> = (found.iter()).map(|(name, of)| (*name, of.len())).collect();
    println!("F# finds {by:?} of {} types", forms.len());
    let names: Vec<&str> = found.into_keys().collect();
    assert_eq!(names, ["O", "add_O", "get_O", "remove_O", "set_O"]);
}
