//! The **opened-module head grid** (#1981): names a referenced assembly
//! supplies, used where a project module is open, crossed with what the
//! project itself declares under the same name.
//!
//! An `open` of a project module may put a module, a type or a value in front
//! of a dotted path's first name, or an extension member behind a later one,
//! and every other scope of the project may too. So each project of the grid
//! declares one [`Kind`] of thing at one [`Place`] under **every** head of
//! [`subjects`] but `System`, which has projects of its own ([`Heads`]), and
//! opens the module `Lib` by one [`Opening`]. A project holds one kind and place
//! because a name declared anywhere in it is a name the walk reads as possibly in
//! scope.
//!
//! The subjects are the heads of the dotted-head corpus ([`head_corpus`])
//! that only its two assemblies supply, alone and in every pair, as an
//! expression, a pattern and a type; and names of FSharp.Core and the BCL in
//! the positions the corpus has no provider for ([`NAMED`]): a bare type, a
//! constructor, an attribute, and a referenced union's case in a pattern.
//!
//! Two properties, over every project:
//!
//! - **sound**: whatever we commit to in the probes is what FCS binds there;
//! - **transparent**: where the project declares nothing the head could be
//!   ([`Kind::may_be_a_head`]), each name answers as it does in the same file
//!   without the `open`. The exceptions ([`Subject::contested`]) are a path
//!   that two things the assemblies put in scope may hold, since which of them
//!   F# reads is an order the walk does not have (#1778), and one that none
//!   holds: with a module open it declines both.
//!
//! The first fails when the walk stops asking what the project declares, the
//! second when it declines more than it must.
//!
//! Neither says anything of a program whose `open`s the walk does not read past at
//! all. So each has a name that only the library has too ([`CONTROL`]), and which
//! programs leave that one unanswered is pinned ([`Program::hides_every_name`]).
//! And which names no program answers is pinned too ([`SILENT`]).
//!
//! With a project module open the walk is also held to more than it is without
//! one, since every name here declined before it asked: it may commit nothing
//! that another referenced assembly's scope changes. So the grid also opens a
//! namespace of a library that declares every name ([`Rival`]), where F#'s
//! order among scopes, `[<AutoOpen>]` modules and extension members decides,
//! and those programs are held to the first property alone.
//!
//! What a project with a syntax error may declare is
//! `opened_module_damage_grid`'s.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::common::head_corpus::{self, Contender, Position, Provider};
use crate::common::tier_corpus::Order;
use crate::common::{
    FileUses, NormalisedProjectUse, ensure_fsharp_core_dll, ensure_head_corpus_built,
    ensure_opened_module_rival_built, ensure_system_runtime_dll, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project, unmodelled_project_binder_failures,
};
use crate::dotted_head_order_grid::errors;
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_cst::parser::{parse, parse_sig};
use borzoi_cst::syntax::{AstNode, ImplFile, SigFile, TextRange};
use borzoi_sema::test_support::{
    AssemblyDecl, DeclaringEntity, StructuralName, assembly_answer_agrees, exact_leaf,
};
use borzoi_sema::{
    AssemblyEnv, ProjectFile, Resolution, ResolvedProject, SourceFile, SyntaxRecovery,
    qualified_names, resolve_project_files,
};

/// One name a referenced assembly supplies, and the probes that use it.
struct Subject {
    /// The name each project declares its [`Kind`] under.
    head: String,
    /// The second part of the probed path, which a declaration that can hold
    /// it does.
    leaf: String,
    /// The probes, whole lines.
    probe: String,
    /// The assembly type an augmentation of the head names in full, when the
    /// head is a type's.
    augmented: Option<String>,
    /// Nothing the assemblies put in scope holds the path's two names, or more
    /// than one thing may, or a type of the first is in the way of a type's path:
    /// with a module open the walk declines it, whatever it does without one.
    contested: bool,
}

/// The last name of a path the library holds only the beginning of, which the
/// walk answers without the module open, and declines with it.
const ABSENT: &str = ".Absent";

/// How a probe begins whose path is among the arguments of a pattern that F# reads
/// as expressions, where a value may be its head. The walk reads each as a pattern
/// without the module open, and declines it with it.
const ARGUMENT: &str = "let argument";

/// A use of a name that only the library has. A program that declines it
/// ([`Program::hides_every_name`]) asks nothing of its other names either.
const CONTROL: &str = "let control () = Math.PI\n";

/// `(head, leaf, probes, augmented)` over FSharp.Core and the BCL. The
/// expressions are written bare, so a declaration of the leaf at any type
/// checks.
const NAMED: &[(&str, &str, &str, Option<&str>)] = &[
    (
        "List",
        "map",
        "let nList () = List.map\nlet eList () : int list = List.Empty\n\
         let tList (x : List<int>) = x\nlet aList () = List<_>.Empty\n",
        Some("Microsoft.FSharp.Collections.List<'T>"),
    ),
    (
        "DateTime",
        "UtcNow",
        "let nDateTime () = DateTime.UtcNow\nlet tDateTime (x : DateTime) = x\n\
         let gDateTime (x : DateTime list) = x\n\
         let qDateTime (x : obj) (y : obj) = DateTime.Equals (x, y)\n",
        Some("System.DateTime"),
    ),
    (
        "String",
        "Empty",
        "let nString () = String.Empty\nlet mString () = String.length\n\
         let tString (x : String) = x\n",
        Some("System.String"),
    ),
    (
        "Option",
        "Some",
        "let nOption () = Option.isSome\nlet sOption () = Option.Some 1\n\
         let iOption () = Option.None.IsSome\n\
         let pOption x =\n    match x with\n    | Option.Some y -> y\n    | _ -> 0\n",
        None,
    ),
    (
        "Result",
        "Ok",
        "let pResult x =\n    match x with\n    | Result.Ok y -> y\n    | Result.Error _ -> 0\n",
        None,
    ),
    (
        "Uri",
        "UriSchemeHttp",
        "let cUri () = Uri \"http://example.com\"\nlet nUri () = Uri.UriSchemeHttp\n\
         let wUri () = new Uri \"http://example.com\"\nlet iUri (x : obj) = x :? Uri\n",
        Some("System.Uri"),
    ),
    // A name the library's head lacks ([`ABSENT`]): F# goes on to a union case
    // of the head's name.
    (
        "TimeSpan",
        "Absent",
        "let nTimeSpan () = TimeSpan.Zero\nlet uTimeSpan () = TimeSpan.Absent\n",
        None,
    ),
    // A method, whose group an extension of its name joins, where a property
    // hides one.
    (
        "Convert",
        "FromBase64String",
        "let xConvert () = Convert.FromBase64String 1\nlet yConvert () = Convert.FromBase64String \"\"\n",
        Some("System.Convert"),
    ),
    (
        "Environment",
        "SpecialFolder",
        "let nEnvironment () = Environment.NewLine\n\
         let tEnvironment (x : Environment.SpecialFolder) = x\n",
        None,
    ),
    (
        "System",
        "DateTime",
        "let nSystem () = System.DateTime.Now\nlet tSystem (x : System.DateTime) = x\n\
         let uSystem () = System.DateTime.Absent\n",
        None,
    ),
    (
        "Nullable",
        "Compare",
        "let cNullable () = new Nullable<int>(3)\nlet tNullable (x : Nullable<int>) = x\n",
        None,
    ),
    (
        "ObsoleteAttribute",
        "Empty",
        "[<Obsolete \"x\">]\nlet aObsolete = 1\n",
        None,
    ),
    (
        "Serializable",
        "Empty",
        "[<Serializable>]\ntype ASerializable() = class end\n",
        None,
    ),
    ("string", "Empty", "let tstring (x : string) = x\n", None),
    // Beside it is `uint32<'Measure>`, of which there is nothing in the metadata.
    ("uint32", "MaxValue", "let tuint32 (x : uint32) = x\n", None),
    // The arguments of `nameof`, and of an active pattern that is named by its path.
    (
        "ValueOption",
        "ValueNone",
        "let argumentOfNameof x =\n    match x with\n    | nameof ValueOption.ValueNone -> 1\n    | _ -> 0\n\
         let argumentOfNamed x =\n    match x with\n    | Head.Elsewhere.Recognisers.Is ValueOption.ValueNone -> 1\n    | _ -> 0\n",
        None,
    ),
];

/// The names in the lines of [`NAMED`] that FCS reads in a library where the project
/// declares nothing, and the walk answers in no program. Of these the grid asks
/// nothing.
const SILENT: &[(&str, &str)] = &[
    ("let aList () = List<_>.Empty", "Empty"),
    ("let iOption () = Option.None.IsSome", "IsSome"),
    ("let nSystem () = System.DateTime.Now", "System"),
    (
        "let qDateTime (x : obj) (y : obj) = DateTime.Equals (x, y)",
        "Equals",
    ),
    ("let tSystem (x : System.DateTime) = x", "System"),
    (
        "| Head.Elsewhere.Recognisers.Is ValueOption.ValueNone -> 1",
        "ValueNone",
    ),
    (
        "| Head.Elsewhere.Recognisers.Is ValueOption.ValueNone -> 1",
        "ValueOption",
    ),
    ("| nameof ValueOption.ValueNone -> 1", "ValueNone"),
    ("| nameof ValueOption.ValueNone -> 1", "ValueOption"),
    ("| nameof ValueOption.ValueNone -> 1", "nameof"),
];

/// Every subject: the corpus's assembly-only heads, then [`NAMED`].
fn subjects() -> Vec<Subject> {
    let assembly_only = |p: Provider| {
        matches!(
            p,
            Provider::OpenedModule
                | Provider::OpenedClass
                | Provider::EnclosingAssembly
                | Provider::ImplicitOpen
                | Provider::AssemblyRoot
        )
    };
    let mut out: Vec<Subject> = head_corpus::cells()
        .into_iter()
        .filter(|cell| cell.contenders.iter().all(|c| assembly_only(c.provider)))
        .map(|cell| {
            // The corpus's class has a static member, and no type in it. In a
            // type's path it may be read first all the same.
            let in_the_way = |c: &Contender| {
                cell.position == Position::Type && c.provider == Provider::OpenedClass
            };
            let holding = cell.contenders.iter().filter(|c| c.holds && !in_the_way(c));
            let contested = holding.count() != 1 || cell.contenders.iter().any(in_the_way);
            Subject {
                leaf: head_corpus::LEAF.to_string(),
                probe: head_corpus::probe_line(&cell),
                augmented: cell
                    .contenders
                    .iter()
                    .any(|c| c.provider == Provider::OpenedClass)
                    .then(|| format!("{}.{}", head_corpus::OPENED, cell.head)),
                contested,
                head: cell.head,
            }
        })
        .collect();
    out.extend(NAMED.iter().map(|(head, leaf, probe, augmented)| Subject {
        head: (*head).to_string(),
        leaf: (*leaf).to_string(),
        probe: (*probe).to_string(),
        augmented: augmented.map(str::to_string),
        contested: false,
    }));
    out
}

/// What a project declares under each head.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Nothing,
    /// A module that holds the leaf, as a literal and as a type.
    Module,
    ModuleWithoutLeaf,
    /// A class with a static member of the leaf's name.
    Class,
    ClassWithoutLeaf,
    Record,
    /// A union with a case of the leaf's name.
    Union,
    Enum,
    Struct,
    Interface,
    Delegate,
    Abbreviation,
    Measure,
    Exception,
    /// A generic class with a static member of the leaf's name.
    Generic,
    /// A class with one, whose name spells out a type parameter that it has not. FCS
    /// reports that ([`SPELLED`]), and finds it by the head's name.
    Spelled,
    /// A value of an anonymous record type with a field of the leaf's name.
    Value,
    /// The same, bound by a pattern that binds another value too.
    BoundValue,
    /// A union case of the head's name, its union with a member of the leaf's.
    UnionCase,
    /// An active-pattern case of the head's name.
    ActivePattern,
    /// A static extension member of the leaf's name on the assembly's type.
    StaticExtension,
    /// The same on its base type, `Object`: no declaration has the head's name.
    BaseExtension,
    /// An abbreviation of a module that holds every leaf ([`ALIASED`]).
    ModuleAlias,
    /// An `extern` prototype of the head's name.
    Extern,
    /// An `[<AutoOpen>]` type with a static member of the head's name.
    AutoOpenType,
}

/// The module every [`Kind::ModuleAlias`] abbreviates.
const ALIASED: &str = "Head.Aliased";

impl Kind {
    const ALL: [Kind; 25] = [
        Kind::Nothing,
        Kind::Module,
        Kind::ModuleWithoutLeaf,
        Kind::Class,
        Kind::ClassWithoutLeaf,
        Kind::Record,
        Kind::Union,
        Kind::Enum,
        Kind::Struct,
        Kind::Interface,
        Kind::Delegate,
        Kind::Abbreviation,
        Kind::Measure,
        Kind::Exception,
        Kind::Generic,
        Kind::Spelled,
        Kind::Value,
        Kind::BoundValue,
        Kind::UnionCase,
        Kind::ActivePattern,
        Kind::StaticExtension,
        Kind::BaseExtension,
        Kind::ModuleAlias,
        Kind::Extern,
        Kind::AutoOpenType,
    ];

    /// Whether the declaration may change what a path of the head's name
    /// reads: anything but a constructor's or a pattern's name, which F#
    /// tries last in an expression's dotted path and never in a type's.
    fn may_be_a_head(self) -> bool {
        !matches!(self, Kind::Nothing | Kind::UnionCase | Kind::ActivePattern)
    }

    /// Whether a namespace may hold the declaration.
    fn fits_a_namespace(self) -> bool {
        !matches!(
            self,
            Kind::Value
                | Kind::BoundValue
                | Kind::ActivePattern
                | Kind::StaticExtension
                | Kind::BaseExtension
                | Kind::Extern
        )
    }

    /// The declaration for `s`, one line per element, or `None` where F# has
    /// none: a case or an exception has an uppercase name, and an extension
    /// needs a type to extend.
    fn declare(self, s: &Subject) -> Option<Vec<String>> {
        let (h, l) = (&s.head, &s.leaf);
        let uppercase = |name: &str| name.starts_with(|c: char| c.is_uppercase());
        // A union or an enum has only uppercase cases.
        let case = if uppercase(l) { l.as_str() } else { "Held" };
        let lines: Vec<String> = match self {
            Kind::Nothing => return None,
            Kind::Module => vec![
                format!("module {h} ="),
                "    [<Literal>]".to_string(),
                format!("    let {l} = 2"),
                format!("    type {l}() = class end"),
            ],
            Kind::ModuleWithoutLeaf => {
                vec![format!("module {h} ="), "    let Unrelated = 2".to_string()]
            }
            Kind::Class => vec![
                format!("type {h}() ="),
                format!("    static member {l} = 2"),
            ],
            Kind::ClassWithoutLeaf => vec![
                format!("type {h}() ="),
                "    static member Unrelated = 2".to_string(),
            ],
            Kind::Record => vec![
                format!("type {h} ="),
                format!("    {{ In{h} : int }}"),
                format!("    static member {l} = 2"),
            ],
            Kind::Union => vec![
                format!("type {h} ="),
                format!("    | {case}"),
                format!("    | Spare{h}"),
            ],
            Kind::Enum => vec![
                format!("type {h} ="),
                format!("    | {case} = 1"),
                format!("    | Spare{h} = 2"),
            ],
            Kind::Struct => vec![
                "[<Struct>]".to_string(),
                format!("type {h} ="),
                format!("    val In{h} : int"),
            ],
            Kind::Interface => vec![format!("type {h} ="), "    abstract Go : int".to_string()],
            Kind::Delegate => vec![format!("type {h} = delegate of int -> int")],
            Kind::Abbreviation => vec![format!("type {h} = int64")],
            Kind::Measure => vec!["[<Measure>]".to_string(), format!("type {h}")],
            Kind::Exception if uppercase(h) => vec![format!("exception {h} of int")],
            Kind::Generic => vec![
                format!("type {h}<'T>() ="),
                format!("    static member {l} = 2"),
            ],
            Kind::Spelled => vec![
                format!("type ``{h}`1``() ="),
                format!("    static member {l} = 2"),
            ],
            Kind::Value => vec![format!("let {h} = {{| {l} = 2 |}}")],
            Kind::BoundValue => vec![format!("let {h}, Spare{h} = {{| {l} = 2 |}}, 2")],
            Kind::UnionCase if uppercase(h) => vec![
                format!("type CaseOf{h} ="),
                format!("    | {h}"),
                format!("    | Spare{h}"),
                format!("    member _.{l} = 2"),
            ],
            Kind::ActivePattern if uppercase(h) => vec![format!(
                "let (|{h}|_|) (x : int) = if x > 2 then Some x else None"
            )],
            Kind::Exception | Kind::UnionCase | Kind::ActivePattern => return None,
            // The corpus's heads all have one leaf, which one type can declare
            // but once.
            Kind::BaseExtension => {
                s.augmented.as_ref().filter(|ty| !ty.starts_with("Head."))?;
                vec![
                    "type System.Object with".to_string(),
                    format!("    static member {l} (x : int) = x"),
                ]
            }
            Kind::ModuleAlias => vec![format!("module {h} = {ALIASED}")],
            Kind::Extern => vec![
                "[<System.Runtime.InteropServices.DllImport(\"head\")>]".to_string(),
                format!("extern int {h}(int x)"),
            ],
            Kind::AutoOpenType => vec![
                "[<AutoOpen>]".to_string(),
                format!("type AutoOpenOf{h} ="),
                format!("    static member {h} = {{| {l} = 2 |}}"),
            ],
            Kind::StaticExtension => {
                let ty = s.augmented.as_deref()?;
                vec![
                    format!("type {ty} with"),
                    format!("    static member {l} (x : int) = x"),
                ]
            }
        };
        Some(lines)
    }
}

/// Where the project declares it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    /// Directly in the opened module.
    Opened,
    /// In an `[<AutoOpen>]` module of the opened module.
    OpenedAuto,
    /// In an `[<AutoOpen>]` module of an `[<AutoOpen>]` module of it.
    OpenedAutoNested,
    /// In a module of it whose `[<AutoOpen>]` is written through an
    /// abbreviation.
    OpenedAliasedAuto,
    /// In a module of it that nothing opens.
    OpenedPlain,
    /// In the opened module, `private` to it.
    OpenedPrivate,
    /// In a module nothing opens.
    Unopened,
    /// In the probe file's own namespace.
    Enclosing,
    /// In an `[<AutoOpen>]` module of the probe file's own namespace.
    EnclosingAuto,
    /// In the project's fragment of the namespace the probe file opens.
    OpenedNamespace,
    /// In the root namespace.
    Root,
    /// In the probe file, before its `open`s.
    ThisBefore,
    /// In the probe file, after its `open`s.
    ThisAfter,
    /// In an `[<AutoOpen>]` module of the probe file.
    ThisAuto,
    /// Directly in the opened module, which has a signature that exposes it.
    SignedExposed,
    /// Directly in the opened module, whose signature leaves it out.
    SignedHidden,
    /// In a module of the opened module that only the signature makes
    /// `[<AutoOpen>]`.
    SignedAuto,
    /// As a file's own module, or a namespace, of the head's name, in `parent`:
    /// one file to a head.
    Container { namespace: bool, parent: Parent },
    /// As the module that a file of the head's name with no header is. FCS
    /// reports that ([`NO_HEADER`]) and reads it all the same.
    Headerless,
    /// In a module at the path of the probe file's own namespace, inside an
    /// `[<AutoOpen>]` module of the root. F# opens that with the namespace.
    LentEnclosing,
    /// In a module that a `namespace global` block of the probe file opens, before
    /// the namespace the probes are in.
    OpenedInGlobalBlock,
    /// In a module after the probes, within their `rec` module, which opens it
    /// before them.
    OpenedBeforeInRec,
    /// In the module of another file that the probes' `rec` module opens after them.
    /// FCS reports that, and has it open throughout.
    OpenedAfterInRec,
}

/// How FCS's error on a file with no header begins.
const NO_HEADER: &str = "Files in libraries or multiple-file applications must begin with";

/// How FCS's error on a [`Kind::Spelled`] begins.
const SPELLED: &str = "Invalid namespace, module, type or union case name";

/// The namespace a [`Place::Container`] is in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Parent {
    /// The probe file's own.
    Enclosing,
    /// One the probe file opens.
    Opened,
    Root,
    /// One that nothing puts in scope.
    Elsewhere,
}

impl Parent {
    const ALL: [Parent; 4] = [
        Parent::Enclosing,
        Parent::Opened,
        Parent::Root,
        Parent::Elsewhere,
    ];

    /// The parent's path, with the dot after it.
    fn prefix(self) -> String {
        match self {
            Parent::Enclosing => "Head.Enclosing.".to_string(),
            Parent::Opened => format!("{}.", head_corpus::OPENED),
            Parent::Root => String::new(),
            Parent::Elsewhere => "Head.Elsewhere.".to_string(),
        }
    }
}

impl Place {
    fn all() -> impl Iterator<Item = Place> {
        let containers = [false, true]
            .into_iter()
            .flat_map(|namespace| Parent::ALL.map(|parent| Place::Container { namespace, parent }));
        Place::IN_A_FILE
            .into_iter()
            .chain(containers)
            .chain([Place::Headerless])
            .chain(Place::UNREAD)
    }

    /// The places the walk does not know to be in scope.
    const UNREAD: [Place; 4] = [
        Place::LentEnclosing,
        Place::OpenedInGlobalBlock,
        Place::OpenedBeforeInRec,
        Place::OpenedAfterInRec,
    ];

    /// The places that hold every head's declaration in one file.
    const IN_A_FILE: [Place; 17] = [
        Place::Opened,
        Place::OpenedAuto,
        Place::OpenedAutoNested,
        Place::OpenedAliasedAuto,
        Place::OpenedPlain,
        Place::OpenedPrivate,
        Place::Unopened,
        Place::Enclosing,
        Place::EnclosingAuto,
        Place::OpenedNamespace,
        Place::Root,
        Place::ThisBefore,
        Place::ThisAfter,
        Place::ThisAuto,
        Place::SignedExposed,
        Place::SignedHidden,
        Place::SignedAuto,
    ];

    /// Whether `kind` can be written here.
    fn holds(self, kind: Kind) -> bool {
        match self {
            Place::Enclosing | Place::OpenedNamespace | Place::Root => kind.fits_a_namespace(),
            // The signature's side is written for these alone ([`signature_of`]).
            Place::SignedExposed | Place::SignedHidden | Place::SignedAuto => {
                matches!(
                    kind,
                    Kind::Module | Kind::Class | Kind::Value | Kind::BoundValue
                )
            }
            // Every name is declined past one of these, whatever is there.
            _ if Place::UNREAD.contains(&self) => {
                matches!(kind, Kind::Module | Kind::Class | Kind::Value)
            }
            // An extension or a pattern takes no accessibility there, and a
            // `private` case is its type's.
            Place::OpenedPrivate => matches!(
                kind,
                Kind::Module
                    | Kind::Class
                    | Kind::Union
                    | Kind::Abbreviation
                    | Kind::Value
                    | Kind::BoundValue
            ),
            // What is not in scope is held to change nothing, and a leaf that
            // is another subject's head would be a type of the project's.
            Place::Container {
                parent: Parent::Elsewhere,
                ..
            } => kind == Kind::ModuleWithoutLeaf,
            Place::Container { .. } | Place::Headerless => {
                matches!(kind, Kind::Module | Kind::ModuleWithoutLeaf)
            }
            _ => true,
        }
    }

    /// Whether what is declared here is in no scope of the probe file.
    fn is_out_of_scope(self) -> bool {
        matches!(
            self,
            Place::Container {
                parent: Parent::Elsewhere,
                ..
            }
        )
    }
}

/// How the module `Lib` is declared and opened.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Opening {
    /// A file's own `module Head.Lib`, opened in full.
    Header,
    /// A file's own `module HeadLib`, at the root.
    RootHeader,
    /// Nested in the probe file's namespace, opened by its short name.
    Relative,
    /// Nested in the probe file's namespace, opened in full.
    Full,
    /// Nested in a namespace the probe file opens first.
    Chained,
    /// Nested in another module, opened in full.
    InModule,
    /// A file's own module at the path of a namespace of the library
    /// ([`Rival`]) that has a class of every head's name: the `open` brings
    /// both.
    AtANamespace,
    /// A file's own module at the root, opened by a name that also shortens
    /// to that namespace: the `open` brings both.
    NamedAsANamespace,
}

impl Opening {
    const ALL: [Opening; 8] = [
        Opening::Header,
        Opening::RootHeader,
        Opening::Relative,
        Opening::Full,
        Opening::Chained,
        Opening::InModule,
        Opening::AtANamespace,
        Opening::NamedAsANamespace,
    ];

    /// Whether the `open` brings an assembly's namespace with the module. The
    /// walk does not look a name up there, so it reads none past the `open`.
    fn brings_a_namespace(self) -> bool {
        matches!(self, Opening::AtANamespace | Opening::NamedAsANamespace)
    }

    /// The lines above the module's contents, and the contents' indent.
    fn header(self) -> (&'static str, &'static str) {
        match self {
            Opening::Header => ("module Head.Lib\n", ""),
            Opening::RootHeader => ("module HeadLib\n", ""),
            Opening::Relative | Opening::Full => {
                ("namespace Head.Enclosing\n\nmodule Lib =\n", "    ")
            }
            Opening::Chained => ("namespace Head.Holder\n\nmodule Lib =\n", "    "),
            Opening::InModule => (
                "module Head.Outer\n\nlet outerAnchor = 1\n\nmodule Lib =\n",
                "    ",
            ),
            Opening::AtANamespace => ("module Head.RivalClass\n", ""),
            Opening::NamedAsANamespace => ("module RivalClass\n", ""),
        }
    }

    /// What the probe file opens before the module, and the module's `open`.
    fn opens(self) -> (&'static str, &'static str) {
        match self {
            Opening::Header => ("", "open Head.Lib"),
            Opening::RootHeader => ("", "open HeadLib"),
            Opening::Relative => ("", "open Lib"),
            Opening::Full => ("", "open Head.Enclosing.Lib"),
            Opening::Chained => ("open Head.Holder\n", "open Lib"),
            Opening::InModule => ("", "open Head.Outer.Lib"),
            Opening::AtANamespace => ("", "open Head.RivalClass"),
            Opening::NamedAsANamespace => ("open Head\n", "open RivalClass"),
        }
    }
}

/// A namespace of the library that declares every head as `kind`, which the
/// probe file opens too.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Rival {
    kind: Kind,
    /// In an `[<AutoOpen>]` module of the namespace, not directly in it.
    auto: bool,
    /// Opened after every other namespace, not before.
    last: bool,
}

impl Rival {
    /// The namespaces, each once for each place in the order of `open`s.
    fn all() -> impl Iterator<Item = Rival> {
        Kind::ALL
            .into_iter()
            // An abbreviation is its own file's alone, and F# compiles no library with
            // a class that spells out its parameters.
            .filter(|&kind| !matches!(kind, Kind::Nothing | Kind::ModuleAlias | Kind::Spelled))
            .flat_map(|kind| [(kind, false), (kind, true)])
            .filter(|&(kind, auto)| auto || kind.fits_a_namespace())
            .flat_map(|(kind, auto)| [false, true].map(|last| Rival { kind, auto, last }))
    }

    fn namespace(self) -> String {
        let auto = if self.auto { "Auto" } else { "" };
        format!("Head.Rival{auto}{:?}", self.kind)
    }

    /// The library's source.
    fn library(subjects: &[Subject]) -> String {
        let mut out = String::new();
        for rival in Rival::all().filter(|r| r.last) {
            let _ = write!(
                out,
                "namespace {}\n\ntype Anchor() = class end\n",
                rival.namespace()
            );
            let indent = if rival.auto { "    " } else { "" };
            let declared: String = subjects
                .iter()
                // The probe file's `open System` would name one of that name.
                .filter(|s| s.head != "System")
                // The library does not reference the corpus's assemblies.
                .filter(|s| {
                    rival.kind != Kind::StaticExtension
                        || !s
                            .augmented
                            .as_ref()
                            .is_some_and(|ty| ty.starts_with("Head."))
                })
                .filter_map(|s| rival.kind.declare(s))
                .map(|lines| indented(&lines, indent))
                .collect();
            if rival.auto {
                out.push_str(&module(
                    "[<AutoOpen>]\nmodule Auto",
                    "anchor",
                    &declared,
                    "",
                ));
            } else {
                out.push_str(&declared);
            }
            out.push('\n');
        }
        out
    }
}

/// Which heads a project declares. One called `System` may be what the probe
/// file's `open System` names, and then no name in the file is the library's for
/// certain, so it is in a project of its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Heads {
    AllButSystem,
    /// That one alone, with the probes of [`NAMED`].
    System,
}

/// One project of the grid.
#[derive(Clone, Copy, Debug)]
struct Program {
    kind: Kind,
    heads: Heads,
    place: Place,
    opening: Opening,
    /// The module's `open` comes before the namespaces', not after.
    module_first: bool,
    refs: Order,
    rival: Option<Rival>,
    /// The probe file has an `open type` too.
    open_type: bool,
}

impl Program {
    /// `kind` at `place`, the module being opened last by its full name.
    fn new(kind: Kind, place: Place) -> Program {
        Program {
            kind,
            heads: Heads::AllButSystem,
            place,
            opening: Opening::Header,
            module_first: false,
            refs: Order::ContributorFirst,
            rival: None,
            open_type: false,
        }
    }

    fn declares(self, s: &Subject) -> bool {
        (s.head == "System") == (self.heads == Heads::System)
    }

    /// Whether something in scope may hold any name, so that past the module's
    /// `open` the walk answers no dotted one. This is exact: any other program
    /// answers [`CONTROL`].
    fn hides_every_name(self) -> bool {
        let is_opened = matches!(
            self.place,
            Place::Opened
                | Place::OpenedAuto
                | Place::OpenedAutoNested
                | Place::OpenedAliasedAuto
                | Place::OpenedPlain
        );
        let is_signed = matches!(
            self.place,
            Place::SignedExposed | Place::SignedHidden | Place::SignedAuto
        );
        // The walk does not list what these bring.
        let is_unlisted = match self.kind {
            Kind::ModuleAlias => is_opened,
            Kind::Extern => is_opened || self.place == Place::EnclosingAuto,
            Kind::AutoOpenType => {
                is_opened
                    || matches!(
                        self.place,
                        Place::Enclosing | Place::EnclosingAuto | Place::OpenedNamespace
                    )
            }
            _ => false,
        };
        is_unlisted
            || is_signed
            || Place::UNREAD.contains(&self.place)
            || self.opening.brings_a_namespace()
            || self.open_type
            || self
                .rival
                .is_some_and(|rival| rival.kind == Kind::AutoOpenType)
    }
}

/// Every kind at every place that holds it, by one opening; what decides most
/// (nothing, and a module or a class the `open` brings) by every opening, on
/// each side of the namespaces' `open`s, in both reference orders; a project
/// that declares nothing, beside every [`Rival`]; and every kind in the opened
/// module, beside an `open type`. Each is a program for each of [`Heads`].
fn programs() -> Vec<Program> {
    let mut out = Vec::new();
    for kind in Kind::ALL {
        for place in Place::all() {
            if place.holds(kind) && (kind != Kind::Nothing || place == Place::Opened) {
                out.push(Program::new(kind, place));
            }
        }
        if Place::Opened.holds(kind) {
            out.push(Program {
                open_type: true,
                ..Program::new(kind, Place::Opened)
            });
        }
    }
    for opening in Opening::ALL {
        for module_first in [false, true] {
            for (kind, place) in [
                (Kind::Nothing, Place::Opened),
                (Kind::Module, Place::Opened),
                (Kind::Module, Place::OpenedAuto),
                (Kind::Class, Place::Opened),
            ] {
                let orders: &[Order] = if kind == Kind::Nothing {
                    &Order::ALL
                } else {
                    &[Order::DecoyFirst]
                };
                out.extend(orders.iter().map(|&refs| Program {
                    opening,
                    module_first,
                    refs,
                    ..Program::new(kind, place)
                }));
            }
        }
    }
    out.extend(Rival::all().map(|rival| Program {
        rival: Some(rival),
        ..Program::new(Kind::Nothing, Place::Opened)
    }));
    let alone = |p: Program| Program {
        heads: Heads::System,
        ..p
    };
    let declares_one = |p: &Program| {
        // F# rejects the probe file's `open System` where that shortens to a
        // namespace of its own (FS0893).
        let rejects_the_open = Place::Container {
            namespace: true,
            parent: Parent::Enclosing,
        };
        p.kind != Kind::Nothing && p.place != rejects_the_open
    };
    let systems: Vec<Program> = out
        .iter()
        .copied()
        .filter(declares_one)
        .map(alone)
        .collect();
    out.extend(systems);
    out
}

/// `lines` at `indent`.
fn indented(lines: &[String], indent: &str) -> String {
    lines.iter().fold(String::new(), |mut out, line| {
        let _ = writeln!(out, "{indent}{line}");
        out
    })
}

/// What a module that holds `leaf` declares: a literal and a type.
fn leaf_in_a_module(leaf: &str) -> String {
    format!("[<Literal>]\nlet {leaf} = 2\ntype {leaf}() = class end\n")
}

/// A module `header` at `indent` holding an anchor and `body`, a declaration
/// list that sits one level in.
fn module(header: &str, anchor: &str, body: &str, indent: &str) -> String {
    format!("{indent}{header} =\n{indent}    let {anchor} = 1\n{body}")
}

/// The signature's lines for what [`Kind::declare`] writes.
fn signature_of(kind: Kind, s: &Subject) -> Vec<String> {
    let (h, l) = (&s.head, &s.leaf);
    match kind {
        Kind::Module => vec![
            format!("module {h} ="),
            "    [<Literal>]".to_string(),
            format!("    val {l} : int = 2"),
            "    [<Class>]".to_string(),
            format!("    type {l} ="),
            format!("        new : unit -> {l}"),
        ],
        Kind::Class => vec![
            "[<Class>]".to_string(),
            format!("type {h} ="),
            format!("    new : unit -> {h}"),
            format!("    static member {l} : int"),
        ],
        Kind::Value => vec![format!("val {h} : {{| {l} : int |}}")],
        Kind::BoundValue => vec![
            format!("val {h} : {{| {l} : int |}}"),
            format!("val Spare{h} : int"),
        ],
        other => unreachable!("no signature is written for {other:?}"),
    }
}

/// The files of a program, the probe file last, and where its probes start.
struct Sources {
    files: Vec<(String, String)>,
    /// Where [`CONTROL`] starts, just before the probes.
    control_at: usize,
    /// Where each subject's probes start.
    probe_starts: Vec<usize>,
    /// The `open` of the module, in the probe file.
    module_open: (usize, usize),
}

fn sources(p: Program, subjects: &[Subject]) -> Sources {
    let declared: Vec<&Subject> = subjects.iter().filter(|s| p.declares(s)).collect();
    // The declarations, at an indent, when they belong at `place`.
    let at = |place: Place, indent: &str| -> String {
        if p.place != place {
            return String::new();
        }
        declared
            .iter()
            .filter_map(|s| p.kind.declare(s))
            .map(|lines| indented(&lines, indent))
            .collect()
    };
    let mut files = Vec::new();

    // The abbreviation makes every attribute of the project one that may be
    // `[<AutoOpen>]`, so only the place that needs it has it.
    if p.place == Place::OpenedAliasedAuto {
        files.push((
            "Alias.fs".to_string(),
            "module Head.Alias\n\ntype AO = AutoOpenAttribute\n".to_string(),
        ));
    }

    if p.kind == Kind::ModuleAlias {
        let mut aliased = format!("module {ALIASED}\n\nlet aliasedAnchor = 1\n");
        let leaves: BTreeSet<&str> = subjects.iter().map(|s| s.leaf.as_str()).collect();
        aliased.extend(leaves.into_iter().map(leaf_in_a_module));
        files.push(("Aliased.fs".to_string(), aliased));
    }

    let (header, indent) = p.opening.header();
    let inner = format!("{indent}    ");
    let innermost = format!("{inner}    ");
    let mut lib = format!("{header}{indent}let libAnchor = 1\n");
    lib.push_str(&at(Place::Opened, indent));
    if p.place == Place::OpenedPrivate {
        for lines in declared.iter().filter_map(|s| p.kind.declare(s)) {
            // The accessibility follows the declaration's keyword.
            let (keyword, rest) = lines[0].split_once(' ').expect("a declaration");
            let mut lines = lines.clone();
            lines[0] = format!("{keyword} private {rest}");
            lib.push_str(&indented(&lines, indent));
        }
    }
    match p.place {
        Place::OpenedAuto => lib.push_str(&module(
            &format!("[<AutoOpen>]\n{indent}module Inner"),
            "innerAnchor",
            &at(Place::OpenedAuto, &inner),
            indent,
        )),
        Place::OpenedAutoNested => {
            let nested = module(
                &format!("[<AutoOpen>]\n{inner}module Innermost"),
                "innermostAnchor",
                &at(Place::OpenedAutoNested, &innermost),
                &inner,
            );
            lib.push_str(&module(
                &format!("[<AutoOpen>]\n{indent}module Inner"),
                "innerAnchor",
                &nested,
                indent,
            ));
        }
        Place::OpenedAliasedAuto => lib.push_str(&module(
            &format!("[<Head.Alias.AO>]\n{indent}module Inner"),
            "innerAnchor",
            &at(Place::OpenedAliasedAuto, &inner),
            indent,
        )),
        Place::OpenedPlain => lib.push_str(&module(
            "module Inner",
            "innerAnchor",
            &at(Place::OpenedPlain, &inner),
            indent,
        )),
        Place::SignedExposed | Place::SignedHidden | Place::SignedAuto => {
            assert_eq!(indent, "", "a signed module is a file's own");
            let mut signature = "module Head.Lib\n\nval libAnchor : int\n".to_string();
            let exposed = |indent: &str| -> String {
                declared
                    .iter()
                    .map(|s| indented(&signature_of(p.kind, s), indent))
                    .collect()
            };
            match p.place {
                Place::SignedExposed => {
                    signature.push_str(&exposed(""));
                    lib.push_str(&at(Place::SignedExposed, ""));
                }
                Place::SignedHidden => lib.push_str(&at(Place::SignedHidden, "")),
                _ => {
                    signature
                        .push_str("\n[<AutoOpen>]\nmodule Inner =\n    val innerAnchor : int\n");
                    signature.push_str(&exposed("    "));
                    lib.push_str(&module(
                        "module Inner",
                        "innerAnchor",
                        &at(Place::SignedAuto, "    "),
                        "",
                    ));
                }
            }
            files.push(("Lib.fsi".to_string(), signature));
        }
        _ => {}
    }
    files.push(("Lib.fs".to_string(), lib));

    if let Place::Container { namespace, parent } = p.place {
        for (i, s) in declared.iter().enumerate() {
            let keyword = if namespace { "namespace" } else { "module" };
            let mut file = format!("{keyword} {}{}\n\n", parent.prefix(), s.head);
            file.push_str(&match p.kind {
                Kind::Module if namespace => format!("type {}() = class end\n", s.leaf),
                Kind::Module => leaf_in_a_module(&s.leaf),
                _ => format!("type Unrelated{i}() = class end\n"),
            });
            files.push((format!("Container{i}.fs"), file));
        }
    }

    if p.place == Place::Headerless {
        for (i, s) in declared.iter().enumerate() {
            // FCS capitalises the module's name, which another head has.
            if s.head.starts_with(char::is_lowercase) {
                continue;
            }
            let contents = match p.kind {
                Kind::Module => leaf_in_a_module(&s.leaf),
                _ => format!("type Unrelated{i}() = class end\n"),
            };
            files.push((format!("{}.fs", s.head), contents));
        }
    }

    let mut elsewhere =
        "namespace Head.Enclosing\n\ntype EnclosingAnchor() = class end\n".to_string();
    elsewhere.push_str(&at(Place::Enclosing, ""));
    if p.place == Place::Unopened {
        elsewhere.push_str(&module(
            "module Unopened",
            "unopenedAnchor",
            &at(Place::Unopened, "    "),
            "",
        ));
    }
    if p.place == Place::EnclosingAuto {
        elsewhere.push_str(&module(
            "[<AutoOpen>]\nmodule EnclosingAuto",
            "enclosingAutoAnchor",
            &at(Place::EnclosingAuto, "    "),
            "",
        ));
    }
    let _ = write!(
        elsewhere,
        "\nnamespace {}\n\ntype OpenedAnchor() = class end\n{}",
        head_corpus::OPENED,
        at(Place::OpenedNamespace, "")
    );
    let _ = write!(
        elsewhere,
        "\nnamespace global\n\ntype RootAnchor() = class end\n{}",
        at(Place::Root, "")
    );
    elsewhere.push_str(
        "\nnamespace Head.Elsewhere\n\nmodule Recognisers =\n    \
         let (|Is|_|) (y : int) (x : int) = (x = y)\n",
    );
    files.push(("Elsewhere.fs".to_string(), elsewhere));
    if p.place == Place::LentEnclosing {
        let mut lender =
            "[<AutoOpen>]\nmodule Prelude\n\nmodule Head =\n    module Enclosing =\n".to_string();
        lender.push_str("        let lentAnchor = 1\n");
        lender.push_str(&at(Place::LentEnclosing, "        "));
        files.push(("Prelude.fs".to_string(), lender));
    }
    for place in [Place::OpenedInGlobalBlock, Place::OpenedAfterInRec] {
        if p.place == place {
            let module = "module Head.Aside\n\nlet asideAnchor = 1\n".to_string();
            files.push(("Aside.fs".to_string(), module + &at(place, "")));
        }
    }

    let (header, indent) = match p.place {
        Place::OpenedInGlobalBlock => (
            "namespace global\n\nopen Head.Aside\n\ntype GlobalAnchor() = class end\n\n\
             namespace Head.Enclosing\n\nmodule Probe =\n",
            "    ",
        ),
        Place::OpenedBeforeInRec | Place::OpenedAfterInRec => {
            ("module rec Head.Enclosing.Probe\n\n", "")
        }
        _ => ("module Head.Enclosing.Probe\n\n", ""),
    };
    let mut probe = at(Place::ThisBefore, "");
    let (before, module_open) = p.opening.opens();
    let rival = |last: bool| match p.rival {
        Some(rival) if rival.last == last => format!("open {}\n", rival.namespace()),
        _ => String::new(),
    };
    let namespaces = format!(
        "{}open System\nopen {}\n{}",
        rival(false),
        head_corpus::OPENED,
        rival(true)
    );
    probe.push('\n');
    if !p.module_first {
        probe.push_str(&namespaces);
    }
    probe.push_str(before);
    let open_at = probe.len();
    probe.push_str(module_open);
    let module_open = (open_at, probe.len());
    probe.push('\n');
    if p.module_first {
        probe.push_str(&namespaces);
    }
    if p.open_type {
        probe.push_str("open type System.Math\n");
    }
    if p.place == Place::OpenedBeforeInRec {
        probe.push_str("open Later\n");
    }
    probe.push('\n');
    probe.push_str(&at(Place::ThisAfter, ""));
    if p.place == Place::ThisAuto {
        probe.push_str(&module(
            "[<AutoOpen>]\nmodule ThisAuto",
            "thisAutoAnchor",
            &at(Place::ThisAuto, "    "),
            "",
        ));
    }
    probe.push('\n');
    let control_at = probe.len();
    probe.push_str(CONTROL);
    let mut probe_starts = Vec::new();
    for s in subjects {
        probe_starts.push(probe.len());
        probe.push_str(&s.probe);
    }
    match p.place {
        Place::OpenedBeforeInRec => probe.push_str(&module(
            "module Later",
            "laterAnchor",
            &at(Place::OpenedBeforeInRec, "    "),
            "",
        )),
        Place::OpenedAfterInRec => probe.push_str("open Head.Aside\n"),
        _ => {}
    }
    // Where what is at `at` ends up, below the header.
    let below = |at: usize| {
        let lines = probe[..at].matches('\n').count() + 1;
        header.len() + at + lines * indent.len()
    };
    let lines: Vec<String> = probe.lines().map(str::to_string).collect();
    files.push((
        "Probe.fs".to_string(),
        format!("{header}{}", indented(&lines, indent)),
    ));
    Sources {
        files,
        control_at: below(control_at),
        probe_starts: probe_starts.into_iter().map(below).collect(),
        module_open: (below(module_open.0), below(module_open.1)),
    }
}

/// The fold of `files`, each carrying what its parse recovered from, as the
/// LSP hands them over.
pub(crate) fn fold(files: &[(String, String)], env: &AssemblyEnv) -> ResolvedProject {
    let parsed: Vec<(SourceFile, SyntaxRecovery)> = files
        .iter()
        .map(|(name, src)| {
            if name.ends_with(".fsi") {
                let p = parse_sig(src);
                assert!(p.errors.is_empty(), "{name}: {:?}\n{src}", p.errors);
                let recovery = SyntaxRecovery::of(&p);
                (
                    SourceFile::Sig(SigFile::cast(p.root).expect("sig file")),
                    recovery,
                )
            } else {
                let p = parse(src);
                assert!(p.errors.is_empty(), "{name}: {:?}\n{src}", p.errors);
                let recovery = SyntaxRecovery::of(&p);
                (
                    SourceFile::Impl(ImplFile::cast(p.root).expect("impl file")),
                    recovery,
                )
            }
        })
        .collect();
    let srcs: Vec<SourceFile> = parsed.iter().map(|(file, _)| file.clone()).collect();
    let paths: Vec<PathBuf> = files.iter().map(|(n, _)| PathBuf::from(n)).collect();
    let project: Vec<ProjectFile> = parsed
        .into_iter()
        .zip(qualified_names(&srcs, &paths))
        .map(|((file, recovery), qnof)| ProjectFile::new(file, qnof, recovery))
        .collect();
    resolve_project_files(&project, env)
}

/// Every name the walk committed at or after `from` in file `idx`, attributes
/// included, in source order.
pub(crate) fn commits(
    proj: &ResolvedProject,
    idx: usize,
    from: usize,
) -> Vec<(TextRange, Resolution)> {
    let file = proj.file(idx);
    let mut out: Vec<(TextRange, Resolution)> = file
        .resolutions()
        .iter()
        .chain(file.attribute_resolutions())
        .map(|(range, res)| (*range, *res))
        .filter(|(range, res)| {
            usize::from(range.start()) >= from
                && !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved)
        })
        .collect();
    out.sort_by_key(|(range, _)| (range.start(), range.end()));
    out
}

/// Whether `res` is what FCS's record `u` names.
pub(crate) fn names(
    env: &AssemblyEnv,
    proj: &ResolvedProject,
    paths: &[PathBuf],
    res: Resolution,
    u: &NormalisedProjectUse,
) -> bool {
    if !matches!(
        res,
        Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. }
    ) {
        return agrees(env, proj, paths, paths.len() - 1, res, u);
    }
    let (Some(assembly), Some(full_name), None) = (&u.assembly, &u.full_name, &u.decl) else {
        return false;
    };
    let expected = AssemblyDecl {
        assembly: assembly.clone(),
        full_name: full_name.clone(),
        leaf: exact_leaf(u.kind.as_deref(), &u.name, Some(&u.name)),
        kind: u.kind.clone(),
        is_constructor: u.is_constructor,
        structural: u
            .declaring_path
            .as_ref()
            .filter(|path| !path.is_empty())
            .map(|path| StructuralName {
                declaring: DeclaringEntity {
                    namespace: u
                        .declaring_namespace
                        .iter()
                        .flat_map(|ns| ns.split('.'))
                        .map(str::to_string)
                        .collect(),
                    path: path.clone(),
                    is_constructor: u.is_constructor,
                },
                leaf: u.name.clone(),
                leaf_arity: u.generic_arity,
            }),
    };
    assembly_answer_agrees(env, res, &expected)
}

/// The subject whose probe holds the byte `at` of the probe file, or the last of them
/// for what comes after them all.
fn subject_at<'a>(subjects: &'a [Subject], probe_starts: &[usize], at: usize) -> &'a Subject {
    let i = probe_starts.partition_point(|&start| start <= at);
    &subjects[i
        .checked_sub(1)
        .expect("a byte after the first probe starts")]
}

/// What one program gave: how many probe names we committed, and what failed.
struct Graded {
    committed: usize,
    /// The names in the probes that are a library's, each with its line: those FCS
    /// reads, and those the walk answers.
    read: BTreeSet<(String, String)>,
    answered: BTreeSet<(String, String)>,
    failures: Vec<String>,
}

fn grade(p: Program, subjects: &[Subject], refs: &[&Path], env: &AssemblyEnv) -> Graded {
    let Sources {
        files,
        control_at,
        probe_starts,
        module_open,
    } = sources(p, subjects);
    let probes_at = probe_starts[0];
    let mut failures = Vec::new();
    let tree: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, s)| (n.as_str(), s.as_str()))
        .collect();
    let (_, written) = fixture_tree("opened_module_head_grid", &tree);
    let paths: Vec<PathBuf> = written.iter().map(|(path, _)| path.clone()).collect();
    let json = invoke_fcs_dump_project_with_refs(
        &paths.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
        refs,
    );
    let last = files.len() - 1;
    let probe = files[last].1.as_str();
    // The declarations are the cells, so FCS must accept them all; a probe
    // may be an error, and then binds what FCS says it does.
    let probes_from_line = probe[..control_at].matches('\n').count() as u64 + 1;
    for (at, message) in errors(&json) {
        if at
            .as_ref()
            .is_none_or(|(name, line)| name != "Probe.fs" || *line < probes_from_line)
            && !(p.place == Place::Headerless && message.starts_with(NO_HEADER))
            && !(p.kind == Kind::Spelled && message.starts_with(SPELLED))
        {
            failures.push(format!("{p:?}: FCS rejects {at:?}: {message}"));
        }
    }
    let fcs = parse_fcs_uses_project(&json, &written);
    let proj = fold(&files, env);
    failures.extend(unmodelled_project_binder_failures(
        &format!("{p:?}"),
        &proj,
        &written,
        &fcs,
    ));
    let uses: &FileUses = fcs
        .iter()
        .find(|f| f.path.file_name() == paths[last].file_name())
        .expect("FCS reports the probe file");

    // FCS says nothing of the arguments of a type that it finds by another number of
    // them.
    let is_an_argument =
        |range: TextRange| &probe[usize::from(range.start())..usize::from(range.end())] == "int";
    let mut ours = commits(&proj, last, probes_at);
    ours.retain(|&(range, _)| !is_an_argument(range));
    let control_end = control_at + CONTROL.trim_end().len();
    let is_control_answered = commits(&proj, last, control_at)
        .iter()
        .any(|(range, _)| usize::from(range.end()) == control_end);
    if p.heads == Heads::AllButSystem && is_control_answered == p.hides_every_name() {
        let is = if is_control_answered {
            "answered"
        } else {
            "declined"
        };
        failures.push(format!("{p:?}: the control is {is}"));
    }
    // FCS records a dotted type over its whole path, and we at its last name.
    let records_at = |range: TextRange| -> Vec<&NormalisedProjectUse> {
        let (start, end) = (usize::from(range.start()), usize::from(range.end()));
        let is_at = |u: &&NormalisedProjectUse| {
            u.end == end && u.start <= start && !probe[u.start..end].contains(char::is_whitespace)
        };
        uses.uses.iter().filter(is_at).collect()
    };
    let fcs_agrees = |range: TextRange, res: Resolution| {
        let mut records = records_at(range).into_iter();
        records.any(|u| names(env, &proj, &paths, res, u))
    };
    for &(range, res) in &ours {
        if !fcs_agrees(range, res) {
            let at = usize::from(range.start());
            failures.push(format!(
                "{p:?}: `{}` in {:?}: we commit {res:?}, FCS binds [{}]",
                &probe[at..usize::from(range.end())],
                subject_at(subjects, &probe_starts, at).probe.trim_end(),
                records_at(range)
                    .iter()
                    .map(|u| render_fcs(Some(u)))
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }
    }

    let line_and_name = |end: usize| {
        let line = probe[..end].rfind('\n').map_or(0, |i| i + 1);
        let line = probe[line..].lines().next().unwrap_or_default();
        let name = probe[..end].rsplit(|c: char| !c.is_alphanumeric()).next();
        (
            line.trim().to_string(),
            name.unwrap_or_default().to_string(),
        )
    };
    let is_a_librarys = |u: &&NormalisedProjectUse| {
        let is_a_name = probe[..u.end].ends_with(char::is_alphanumeric);
        let is_at = u.start >= probes_at && is_a_name && &probe[u.start..u.end] != "int";
        is_at && u.assembly.is_some() && u.decl.is_none()
    };
    let read = uses.uses.iter().filter(is_a_librarys);
    let read = read.map(|u| line_and_name(u.end)).collect();
    let answered = ours.iter().filter(|(_, res)| {
        matches!(
            res,
            Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. }
        )
    });
    let answered = answered
        .map(|(range, _)| line_and_name(range.end().into()))
        .collect();

    // The same file without the module's `open`, its bytes kept in place. A
    // child whose attribute only an abbreviation makes `[<AutoOpen>]` may
    // hold a value of any name, so an `open` of its parent hides every one.
    // A case in the file's own namespace hides what the assemblies hold there,
    // which with a module open the walk asks of a name an `open` supplies.
    if (!p.kind.may_be_a_head() || p.place.is_out_of_scope())
        && (p.kind, p.place) != (Kind::UnionCase, Place::Enclosing)
        && p.place != Place::OpenedAliasedAuto
        && !p.hides_every_name()
        && p.heads == Heads::AllButSystem
        && p.rival.is_none()
    {
        let mut without = files.clone();
        without[last].1.replace_range(
            module_open.0..module_open.1,
            &" ".repeat(module_open.1 - module_open.0),
        );
        let mut alone = commits(&fold(&without, env), last, probes_at);
        alone.retain(|&(range, _)| !is_an_argument(range));
        for (range, res) in alone {
            let at = usize::from(range.start());
            let subject = subject_at(subjects, &probe_starts, at);
            let line_at = probe[..at].rfind("\nlet ").map_or(0, |i| i + 1);
            let is_in_a_pattern = probe[line_at..].starts_with(ARGUMENT);
            // Another answer is one FCS confirmed above: a union case of the
            // project's takes the name of a bare constructor.
            let line = probe[at..].lines().next().unwrap_or_default();
            if !subject.contested
                && !is_in_a_pattern
                && !line.contains(ABSENT)
                && !ours.iter().any(|(r, _)| *r == range)
            {
                failures.push(format!(
                    "{p:?}: `{}` in {:?}: {res:?} without the open, and declined with it at {:?}",
                    &probe[at..usize::from(range.end())],
                    subject.probe.trim_end(),
                    proj.file(last).decline_site(range),
                ));
            }
        }
    }
    Graded {
        committed: ours.len(),
        read,
        answered,
        failures,
    }
}

/// The library's whole source: this grid's namespaces and
/// `opened_module_contest_grid`'s.
pub(crate) fn rival_library() -> String {
    format!(
        "{}\n{}",
        Rival::library(&subjects()),
        crate::opened_module_contest_grid::library()
    )
}

/// Every program, each held to FCS and to the same file without the `open`.
#[test]
fn a_name_past_an_opened_project_module_is_fcs_answer() {
    let (contributor, decoy) = ensure_head_corpus_built();
    let core = ensure_fsharp_core_dll();
    let runtime = ensure_system_runtime_dll();
    let netstandard = runtime
        .parent()
        .expect("the reference pack's directory")
        .join("netstandard.dll");
    let subjects = subjects();
    let (corpus, named) = subjects.split_at(subjects.len() - NAMED.len());
    assert!(corpus.iter().all(|s| s.leaf == head_corpus::LEAF));
    let programs = programs();
    let library = ensure_opened_module_rival_built(&rival_library());
    let refs_of = |p: Program| -> Vec<&Path> {
        let mut refs = match p.refs {
            Order::ContributorFirst => vec![contributor, decoy],
            Order::DecoyFirst => vec![decoy, contributor],
        };
        refs.extend((p.rival.is_some() || p.opening.brings_a_namespace()).then_some(library));
        refs
    };
    let mut envs: Vec<(Vec<&Path>, AssemblyEnv)> = Vec::new();
    for &p in &programs {
        let refs = refs_of(p);
        if !envs.iter().any(|(of, _)| *of == refs) {
            let mut dlls: Vec<&Path> = vec![&core, &runtime, &netstandard];
            dlls.extend(&refs);
            let env = env_of(&dlls);
            envs.push((refs, env));
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let graded = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(&p) = programs.get(i) else { break };
                    let refs = refs_of(p);
                    let (_, env) = envs
                        .iter()
                        .find(|(of, _)| *of == refs)
                        .expect("an env per reference list");
                    let probed = match p.heads {
                        Heads::AllButSystem => &subjects,
                        Heads::System => named,
                    };
                    let g = grade(p, probed, &refs, env);
                    graded.lock().expect("no grader panicked").push((i, g));
                }
            });
        }
    });
    let mut graded = graded.into_inner().expect("no grader panicked");
    graded.sort_by_key(|(i, _)| *i);
    assert_eq!(graded.len(), programs.len());
    let committed: usize = graded.iter().map(|(_, g)| g.committed).sum();
    let failures: Vec<&String> = graded.iter().flat_map(|(_, g)| &g.failures).collect();
    eprintln!(
        "opened_module_head_grid: {} programs of {} names, {committed} names committed",
        programs.len(),
        subjects.len(),
    );
    assert!(
        failures.is_empty(),
        "{} failures, the first of them:\n{}",
        failures.len(),
        failures
            .iter()
            .take(40)
            .map(|f| f.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
    let answered: BTreeSet<_> = graded.iter().flat_map(|(_, g)| &g.answered).collect();
    let of_nothing = graded
        .iter()
        .filter(|(i, _)| programs[*i].kind == Kind::Nothing);
    let read: BTreeSet<_> = of_nothing.flat_map(|(_, g)| &g.read).collect();
    let lines = NAMED.iter().flat_map(|(_, _, probe, _)| probe.lines());
    let lines: BTreeSet<&str> = lines.map(str::trim).collect();
    let silent: Vec<(&str, &str)> = read
        .difference(&answered)
        .map(|(line, name)| (line.as_str(), name.as_str()))
        .filter(|(line, _)| lines.contains(line))
        .collect();
    assert_eq!(
        silent, SILENT,
        "the names that the probes ask nothing of have moved"
    );
}
