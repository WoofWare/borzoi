//! The **own-module names grid** (#1981): names that a referenced assembly
//! supplies, in a file that opens a module of its own project, crossed with
//! what the project declares by the same names.
//!
//! The module may hold a `List` or a `DateTime` of its own, and so may every
//! other part of the project that F# has in scope. So each project of the grid
//! declares something at one [`Place`] under **every** head of [`subjects`], and
//! opens the module `Lib` by one [`Opening`]. The [`Kind`] of thing differs from
//! head to head ([`Turn`]). A head is declared once, because a name that a project
//! declares anywhere is one that the walk may take to be in scope. The head
//! `System` has projects of its own ([`Heads`]).
//!
//! The subjects are the heads of the dotted-head corpus ([`head_corpus`])
//! that only its two assemblies supply, alone and in every pair, as an
//! expression, a pattern and a type; and names of FSharp.Core and the BCL in
//! the positions that the corpus has no provider for ([`NAMED`]): a bare type,
//! a constructor, an attribute, and a referenced union's case in a pattern.
//!
//! Some projects also open a namespace of a library that declares every name
//! ([`Rival`]), at different times ([`When`]). There F# decides by its order among
//! scopes, `[<AutoOpen>]` modules and extension members.
//!
//! Every name that the walk answers past the module's `open` must be what FCS
//! binds there, so any answer is wrong where FCS records nothing, as it does for
//! the start of a path that it can't finish. The names that the walk does answer
//! are in `tests/manifests/own_module_names_grid.txt`, by the project
//! ([`listed`]). A project in which it answers none has no line.
//!
//! That is a [`selection`] of the projects. If two things are together in some project
//! of the grid, such as a kind and a place, they are in one that is selected
//! ([`Program::together`]). The whole of this grid and of `own_module_contest_grid` takes
//! ten times as long. Run it by hand on a change to what the walk answers past such an
//! `open`:
//!
//! ```sh
//! nix develop -c cargo test -p borzoi-sema --test all --profile gate own_module_ -- --ignored --nocapture
//! ```

use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet};
use std::fmt::Write as _;
use std::hash::Hash;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::head_corpus::{self, Provider};
use crate::common::tier_corpus::Order;
use crate::common::{
    FileUses, NormalisedProjectUse, build_own_module_library, ensure_fsharp_core_dll,
    ensure_head_corpus_built, ensure_system_runtime_dll, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project, unmodelled_project_binder_failures,
};
use crate::dotted_head_order_grid::errors;
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_assembly::doc_id::{DocIdDialect, member_doc_ids, type_doc_name};
use borzoi_assembly::{
    AssemblyProjectionSkips, Ecma335Assembly, EcmaView, Entity, EntityKind, PickleLayer, UnionCases,
};
use borzoi_cst::parser::{parse, parse_sig};
use borzoi_cst::syntax::{AstNode, ImplFile, SigFile, TextRange};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_oracle_harness::par_map::par_map;
use borzoi_sema::test_support::{
    AssemblyDecl, DeclaringEntity, StructuralName, assembly_answer_agrees, exact_leaf,
};
use borzoi_sema::{
    AssemblyEnv, MemberIndex, ProjectFile, Resolution, ResolvedProject, SourceFile, SyntaxRecovery,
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
}

impl Subject {
    /// Whether the head is one of the corpus's own.
    fn is_in_the_corpus(&self) -> bool {
        self.leaf == head_corpus::LEAF
    }
}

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
         let qDateTime (x : obj) = DateTime.Equals (x, x)\n",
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
        "let pResult x =\n    match x with\n    | Result.Ok y -> y\n    | _ -> 0\n\
         let rResult x =\n    match x with\n    | Result.Error y -> y\n    | _ -> 0\n",
        None,
    ),
    (
        "Uri",
        "UriSchemeHttp",
        "let cUri () = Uri \"http://example.com\"\nlet nUri () = Uri.UriSchemeHttp\n\
         let wUri () = new Uri \"http://example.com\"\nlet iUri (x : obj) = x :? Uri\n",
        Some("System.Uri"),
    ),
    // A constructor of a class that F# has open before the file's own namespace, and not
    // through an `open` of the file.
    (
        "SealedAttribute",
        "Value",
        "let cSealedAttribute () = SealedAttribute ()\n",
        None,
    ),
    // A name that the library's head lacks: F# goes on to a union case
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
    // F# has a function by most of its types' names in lower case, but not by this one.
    (
        "bool",
        "TrueString",
        "let nbool () = bool.TrueString\nlet tbool (x : bool) = x\n",
        Some("System.Boolean"),
    ),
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
        .map(|cell| Subject {
            leaf: head_corpus::LEAF.to_string(),
            probe: head_corpus::probe_line(&cell),
            augmented: cell
                .contenders
                .iter()
                .any(|c| c.provider == Provider::OpenedClass)
                .then(|| format!("{}.{}", head_corpus::OPENED, cell.head)),
            head: cell.head,
        })
        .collect();
    out.extend(NAMED.iter().map(|(head, leaf, probe, augmented)| Subject {
        head: (*head).to_string(),
        leaf: (*leaf).to_string(),
        probe: (*probe).to_string(),
        augmented: augmented.map(str::to_string),
    }));
    out
}

/// What a project declares under a head.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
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
    /// An exception with such a name and such a member.
    SpelledException,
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
    const ALL: [Kind; 26] = [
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
        Kind::SpelledException,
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
            // The types are written because a probe of the same `rec` module would
            // otherwise have a say in them.
            Kind::Class => vec![
                format!("type {h}() ="),
                format!("    static member {l} : int = 2"),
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
            Kind::SpelledException if uppercase(h) => vec![
                format!("exception ``{h}`1`` of int with"),
                format!("    static member {l} = 2"),
            ],
            Kind::Value => vec![format!("let {h} : {{| {l} : int |}} = {{| {l} = 2 |}}")],
            Kind::BoundValue => vec![format!("let {h}, Spare{h} = {{| {l} = 2 |}}, 2")],
            Kind::UnionCase if uppercase(h) => vec![
                format!("type CaseOf{h} ="),
                format!("    | {h}"),
                format!("    | Spare{h}"),
                format!("    member _.{l} = 2"),
            ],
            Kind::ActivePattern if uppercase(h) => {
                vec![format!("let (|{h}|_|) (x : int) = x > 2")]
            }
            Kind::Exception | Kind::SpelledException | Kind::UnionCase | Kind::ActivePattern => {
                return None;
            }
            // The same for every head of the corpus ([`declarations`]).
            Kind::BaseExtension => {
                s.augmented.as_ref()?;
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

/// The declarations of `declared`, each once.
fn declarations<'a>(
    declared: impl Iterator<Item = (Kind, &'a Subject)>,
) -> impl Iterator<Item = Vec<String>> {
    let mut seen = BTreeSet::new();
    declared
        .filter_map(|(kind, s)| kind.declare(s))
        .filter(move |lines| seen.insert(lines.clone()))
}

/// What is declared under the heads: each of `kinds` in turn, from head to head.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Turn {
    kinds: Vec<Kind>,
    /// The index of the first head's.
    first: usize,
}

impl Turn {
    /// The same under every head.
    fn only(kind: Kind) -> Turn {
        Turn {
            kinds: vec![kind],
            first: 0,
        }
    }

    /// Turns that have each of `kinds` under each head between them. Each kind in `alone` has a
    /// turn to itself, and the rest go round the heads together.
    fn all(kinds: impl IntoIterator<Item = Kind>, alone: &[Kind]) -> Vec<Turn> {
        let (alone, kinds): (Vec<Kind>, Vec<Kind>) =
            kinds.into_iter().partition(|kind| alone.contains(kind));
        let firsts = 0..kinds.len();
        let turn = |first| Turn {
            kinds: kinds.clone(),
            first,
        };
        let alone = alone.into_iter().map(Turn::only);
        firsts.map(turn).chain(alone).collect()
    }

    /// What `s`, the `i`th of the heads, is declared as. It is nothing if its kind has no
    /// declaration for it.
    fn at(&self, i: usize, s: &Subject) -> Kind {
        let kind = self.kinds[(self.first + i) % self.kinds.len()];
        kind.declare(s).map_or(Kind::Nothing, |_| kind)
    }

    /// Its name in the manifest.
    fn label(&self) -> String {
        match self.kinds[..] {
            [only] => format!("{only:?}"),
            _ => format!("turn from {:?}", self.kinds[self.first]),
        }
    }
}

/// Kinds that can stop the walk from answering about other heads too. A project that declares one
/// of them declares nothing else, so that they don't hide what the walk makes of another kind. An
/// extension member may be what any path that ends in its name means, and most heads are probed
/// with the same leaf. With the other three, the walk may not know all that a module brings into
/// scope.
const ALONE: [Kind; 5] = [
    Kind::StaticExtension,
    Kind::BaseExtension,
    Kind::ModuleAlias,
    Kind::Extern,
    Kind::AutoOpenType,
];

/// Where the project declares it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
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
    /// Directly in the opened module, according to its signature alone. FCS reports that
    /// ([`is_unimplemented`]), and later files read it.
    SignedAlone,
    /// The same in the project's fragment of a namespace.
    SignedAloneIn(Parent),
    /// As a [`Container`] of the head's name, in the namespace: one file to a head.
    Container(Container, Parent),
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

/// What holds the declarations of a file.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Container {
    /// The file's own module.
    FilesModule,
    Namespace,
    /// The module that the file is by its name, because it has no header. FCS reports that
    /// ([`NO_HEADER`]) and reads it all the same.
    FileWithoutAHeader,
}

/// How FCS's error on a [`Container::FileWithoutAHeader`] begins.
const NO_HEADER: &str = "Files in libraries or multiple-file applications must begin with";

/// Whether `message` is FCS's error on something that only a signature declares.
fn is_unimplemented(message: &str) -> bool {
    message.starts_with("Module '") && message.contains("' requires a ")
}

/// How FCS's error on the `open` of [`Place::OpenedAfterInRec`] begins.
const LATE_OPEN: &str =
    "In a recursive declaration group, 'open' declarations must come first in each module";

/// How FCS's error on a [`Kind::Spelled`] or a [`Kind::SpelledException`] begins.
const SPELLED: &str = "Invalid namespace, module, type or union case name";

/// The namespace a [`Place::Container`] is in, or a [`Place::SignedAloneIn`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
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
        let containers = [
            Container::FilesModule,
            Container::Namespace,
            Container::FileWithoutAHeader,
        ];
        let containers = containers.into_iter();
        let containers = containers
            .flat_map(|container| Parent::ALL.map(|parent| Place::Container(container, parent)));
        Place::IN_A_FILE.into_iter().chain(containers)
    }

    /// The places that hold every head's declaration in one file.
    const IN_A_FILE: [Place; 25] = [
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
        Place::SignedAlone,
        Place::SignedAloneIn(Parent::Enclosing),
        Place::SignedAloneIn(Parent::Opened),
        Place::SignedAloneIn(Parent::Root),
        Place::LentEnclosing,
        Place::OpenedInGlobalBlock,
        Place::OpenedBeforeInRec,
        Place::OpenedAfterInRec,
    ];

    /// Whether `kind` can be written here.
    fn holds(self, kind: Kind) -> bool {
        match self {
            Place::Enclosing | Place::OpenedNamespace | Place::Root => kind.fits_a_namespace(),
            // The signature's side is written for these alone ([`signature_of`]).
            Place::SignedExposed | Place::SignedHidden | Place::SignedAuto | Place::SignedAlone => {
                matches!(
                    kind,
                    Kind::Module
                        | Kind::Class
                        | Kind::Spelled
                        | Kind::SpelledException
                        | Kind::Value
                        | Kind::BoundValue
                )
            }
            Place::SignedAloneIn(_) => matches!(
                kind,
                Kind::Module | Kind::Class | Kind::Spelled | Kind::SpelledException
            ),
            // The walk answers nothing where these are, whatever they hold.
            Place::OpenedInGlobalBlock | Place::OpenedBeforeInRec | Place::OpenedAfterInRec => {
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
            Place::Container(_, Parent::Elsewhere) => kind == Kind::ModuleWithoutLeaf,
            Place::Container(..) => {
                matches!(kind, Kind::Module | Kind::ModuleWithoutLeaf)
            }
            _ => true,
        }
    }

    /// The turns of nothing and what a project can declare here.
    fn turns(self) -> Vec<Turn> {
        let kinds = Kind::ALL.into_iter();
        let kinds = kinds.filter(|&kind| kind == Kind::Nothing || self.holds(kind));
        Turn::all(kinds, &ALONE)
    }

    /// Its name in the manifest.
    fn label(self) -> String {
        match self {
            Place::Container(container, parent) => {
                let container = match container {
                    Container::FilesModule => "AFilesModule",
                    Container::Namespace => "ANamespace",
                    Container::FileWithoutAHeader => "AFileWithoutAHeader",
                };
                format!("{container}In{parent:?}")
            }
            Place::SignedAloneIn(parent) => format!("SignedAloneIn{parent:?}"),
            _ => format!("{self:?}"),
        }
    }
}

/// How the module `Lib` is declared and opened.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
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
    /// ([`Rival::of_classes`]) that has a class of every head's name: the `open` brings
    /// both.
    AtANamespace,
    /// A file's own module at the root, opened by a name that also shortens
    /// to that namespace: the `open` brings both.
    NamedAsANamespace,
    /// [`Self::Header`], by a path that begins with `global`.
    Global,
    /// [`Self::Header`], by an abbreviation that the probe file declares.
    Abbreviated,
    /// Nested in the probe file, above its `open`s.
    InTheProbeFile,
    /// [`Self::Header`], and the `open` is with the probes in a module of their own.
    WithTheProbes,
    /// [`Self::Header`], after another module of the project's.
    AfterAnother,
    /// The same, before the other.
    BeforeAnother,
}

impl Opening {
    const ALL: [Opening; 14] = [
        Opening::Header,
        Opening::RootHeader,
        Opening::Relative,
        Opening::Full,
        Opening::Chained,
        Opening::InModule,
        Opening::AtANamespace,
        Opening::NamedAsANamespace,
        Opening::Global,
        Opening::Abbreviated,
        Opening::InTheProbeFile,
        Opening::WithTheProbes,
        Opening::AfterAnother,
        Opening::BeforeAnother,
    ];

    /// Whether the `open` brings a namespace of the library with the module.
    fn brings_a_namespace(self) -> bool {
        matches!(self, Opening::AtANamespace | Opening::NamedAsANamespace)
    }

    /// The lines above the module's contents, and the contents' indent.
    fn header(self) -> (&'static str, &'static str) {
        match self {
            Opening::Header
            | Opening::Global
            | Opening::Abbreviated
            | Opening::WithTheProbes
            | Opening::AfterAnother
            | Opening::BeforeAnother => ("module Head.Lib\n", ""),
            Opening::InTheProbeFile => ("module Lib =\n", "    "),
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

    /// What the probe file has before the `open` of the module, and that `open`, with that
    /// of any other module of the project's.
    fn opens(self) -> (&'static str, &'static str) {
        match self {
            Opening::Header | Opening::WithTheProbes => ("", "open Head.Lib"),
            Opening::Global => ("", "open global.Head.Lib"),
            Opening::Abbreviated => ("module Short = Head.Lib\n", "open Short"),
            Opening::InTheProbeFile => ("", "open Lib"),
            Opening::AfterAnother => ("", "open Head.Another\nopen Head.Lib"),
            Opening::BeforeAnother => ("", "open Head.Lib\nopen Head.Another"),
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

/// A namespace of the library that declares the heads, which the probe file opens too.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Rival {
    turn: Turn,
    /// In an `[<AutoOpen>]` module of the namespace, not directly in it.
    auto: bool,
    opened: When,
}

/// When the probe file opens a [`Rival`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum When {
    /// Before the other namespaces.
    First,
    /// After them.
    Last,
    /// In a `namespace global` block that comes before the namespace of the probes. F# has
    /// it open there too.
    InAGlobalBlock,
    /// After the probes, in their `rec` module. FCS reports that ([`LATE_OPEN`]), and has it
    /// open throughout.
    AfterInRec,
}

impl When {
    const ALL: [When; 4] = [
        When::First,
        When::Last,
        When::InAGlobalBlock,
        When::AfterInRec,
    ];

    /// Its name in the manifest.
    fn label(self) -> &'static str {
        match self {
            When::First => "opened first",
            When::Last => "opened last",
            When::InAGlobalBlock => "opened in a global block",
            When::AfterInRec => "opened after the probes in a rec module",
        }
    }
}

impl Rival {
    /// Every turn of what a namespace can declare, directly and in a module, opened at each time.
    fn all() -> Vec<Rival> {
        let mut out = Vec::new();
        for auto in [false, true] {
            let kinds = Kind::ALL.into_iter().filter(|kind| {
                // An abbreviation is its own file's alone, and F# compiles no library with
                // a type that spells out its parameters.
                !matches!(
                    kind,
                    Kind::ModuleAlias | Kind::Spelled | Kind::SpelledException
                ) && (auto || kind.fits_a_namespace())
            });
            // The walk knows more of what a library brings into scope, so fewer kinds stop it.
            for turn in Turn::all(kinds, &[Kind::BaseExtension, Kind::AutoOpenType]) {
                out.extend(When::ALL.map(|opened| Rival {
                    turn: turn.clone(),
                    auto,
                    opened,
                }));
            }
        }
        out
    }

    /// One with a class of every head's name ([`Opening::brings_a_namespace`]).
    fn of_classes() -> Rival {
        Rival {
            turn: Turn::only(Kind::Class),
            auto: false,
            opened: When::First,
        }
    }

    fn namespace(&self) -> String {
        let auto = if self.auto { "Auto" } else { "" };
        let turn = self.turn.label().replace("turn from ", "From");
        format!("Head.Rival{auto}{turn}")
    }

    /// What it declares `s` as, the `i`th of the heads.
    fn at(&self, i: usize, s: &Subject) -> Kind {
        match self.turn.at(i, s) {
            // The probe file's `open System` would name one of that name.
            _ if s.head == "System" => Kind::Nothing,
            // The library does not reference the corpus's assemblies.
            Kind::StaticExtension if s.is_in_the_corpus() => Kind::Nothing,
            kind => kind,
        }
    }

    /// The library's source: the namespaces that `programs` open.
    fn library(programs: &[Program], subjects: &[Subject]) -> String {
        let rivals = programs.iter().filter_map(|p| p.rival.clone());
        let rivals = rivals.chain([Rival::of_classes()]);
        let mut seen = BTreeSet::new();
        let mut out = String::new();
        for rival in rivals.filter(|rival| seen.insert(rival.namespace())) {
            let _ = write!(
                out,
                "namespace {}\n\ntype Anchor() = class end\n",
                rival.namespace()
            );
            let indent = if rival.auto { "    " } else { "" };
            let subjects = subjects.iter().enumerate();
            let declared = subjects.map(|(i, s)| (rival.at(i, s), s));
            let declared: String = declarations(declared)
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
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Heads {
    AllButSystem,
    /// Those of them in [`NAMED`], with their probes alone.
    Named,
    /// That one alone, with the probes of [`NAMED`].
    System,
}

/// One project of the grid.
#[derive(Clone)]
struct Program {
    /// What it declares under its [`Heads`].
    turn: Turn,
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

/// One of the things that a project is made of.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Choice {
    Head(usize),
    Kind(Kind),
    Place(Place),
    Opening(Opening),
    ModuleFirst(bool),
    ContributorFirst(bool),
    RivalsKind(Kind),
    RivalIsAuto(bool),
    RivalOpened(When),
    OpenType(bool),
    Heads(Heads),
}

impl Program {
    /// `turn` at `place`, the module being opened last by its full name.
    fn new(turn: Turn, place: Place) -> Program {
        Program {
            turn,
            heads: Heads::AllButSystem,
            place,
            opening: Opening::Header,
            module_first: false,
            refs: Order::ContributorFirst,
            rival: None,
            open_type: false,
        }
    }

    /// Those of `subjects` that it probes.
    fn probed<'a>(&self, subjects: &'a [Subject]) -> &'a [Subject] {
        match self.heads {
            Heads::AllButSystem => subjects,
            Heads::Named | Heads::System => &subjects[subjects.len() - NAMED.len()..],
        }
    }

    /// What it declares `s` as, the `i`th of the heads that it probes.
    fn at(&self, i: usize, s: &Subject) -> Kind {
        let is_declared = (s.head == "System") == (self.heads == Heads::System);
        // FCS capitalises such a file's name, and some file systems take it for the one of
        // another head.
        let is_another = matches!(
            self.place,
            Place::Container(Container::FileWithoutAHeader, _)
        ) && s.head.starts_with(char::is_lowercase);
        match is_declared && !is_another {
            true => self.turn.at(i, s),
            false => Kind::Nothing,
        }
    }

    /// What `s`, the `i`th of the heads that it probes, is declared as: by the library if there is
    /// a [`Rival`], and by the project otherwise. The manifest lists the answers by that.
    fn listed_under(&self, i: usize, s: &Subject) -> Kind {
        match &self.rival {
            Some(rival) => rival.at(i, s),
            None => self.at(i, s),
        }
    }

    /// Every two things that the project has together, if it probes `heads`. A head counts only with
    /// the kind that the project declares it as, and only if the kinds go round the heads.
    /// Everything else counts with everything else.
    fn together(&self, heads: &[Subject]) -> Vec<[Choice; 2]> {
        let mut choices = vec![
            Choice::Place(self.place),
            Choice::Opening(self.opening),
            Choice::ModuleFirst(self.module_first),
            Choice::ContributorFirst(self.refs == Order::ContributorFirst),
            Choice::OpenType(self.open_type),
            Choice::Heads(self.heads),
        ];
        let heads = || heads.iter().enumerate();
        let mut kinds: HashSet<Choice> = HashSet::new();
        kinds.extend(heads().map(|(i, s)| Choice::Kind(self.at(i, s))));
        if let Some(rival) = &self.rival {
            choices.push(Choice::RivalIsAuto(rival.auto));
            choices.push(Choice::RivalOpened(rival.opened));
            kinds.extend(heads().map(|(i, s)| Choice::RivalsKind(rival.at(i, s))));
        }
        let mut out = Vec::new();
        for (i, &one) in choices.iter().enumerate() {
            let others = choices[i + 1..].iter().chain(&kinds);
            out.extend(others.map(|&other| [one, other]));
        }
        if self.turn.kinds.len() > 1 {
            out.extend(heads().map(|(i, s)| [Choice::Head(i), Choice::Kind(self.at(i, s))]));
        }
        out
    }

    /// Its key in the manifest.
    fn label(&self) -> String {
        let mut out = format!("{} at {}", self.turn.label(), self.place.label());
        if self.opening != Opening::Header {
            let _ = write!(out, ", opened as {:?}", self.opening);
        }
        if self.module_first {
            out.push_str(", before the namespaces");
        }
        if self.refs != Order::ContributorFirst {
            let _ = write!(out, ", {}", self.refs.label());
        }
        if let Some(rival) = &self.rival {
            let auto = if rival.auto { "auto-opened " } else { "" };
            let (turn, when) = (rival.turn.label(), rival.opened.label());
            let _ = write!(out, ", the library's {auto}{turn} {when}");
        }
        if self.open_type {
            out.push_str(", with an open type");
        }
        out.push_str(match self.heads {
            Heads::AllButSystem => "",
            Heads::Named => ", for the named",
            Heads::System => ", for System alone",
        });
        out
    }
}

/// The projects of `extent`. The whole grid has
///
/// - everything that a place can hold, at every place, with one opening;
/// - everything that the opened module can hold, with an `open type` in the probe file;
/// - what decides most (nothing, and one of each sort of thing that the `open` brings), with every
///   opening, before and after the namespaces' `open`s, and with the references in both orders;
/// - nothing, with every [`Rival`];
/// - everything that a place can hold under the head `System`, at every place.
fn programs(extent: Extent) -> Vec<Program> {
    let mut out = Vec::new();
    for place in Place::all() {
        let turns = place.turns().into_iter();
        out.extend(turns.map(|turn| Program::new(turn, place)));
    }
    let turns = Place::Opened.turns().into_iter();
    out.extend(turns.map(|turn| Program {
        open_type: true,
        ..Program::new(turn, Place::Opened)
    }));
    for opening in Opening::ALL {
        let mut decisive = vec![
            Kind::Nothing,
            Kind::Module,
            Kind::Class,
            Kind::Value,
            Kind::Extern,
            Kind::StaticExtension,
        ];
        // The value wins there over a type that F# reads (#2499).
        decisive.retain(|&kind| kind != Kind::Value || opening != Opening::NamedAsANamespace);
        let turns = Turn::all(decisive, &ALONE).into_iter();
        let turns = turns.map(|turn| (turn, Place::Opened));
        let inner = Turn::all([Kind::Nothing, Kind::Module], &[]).into_iter();
        let inner = inner.map(|turn| (turn, Place::OpenedAuto));
        for (turn, place) in turns.chain(inner) {
            for module_first in [false, true] {
                // The probes' own module comes after the namespaces.
                if module_first && opening == Opening::WithTheProbes {
                    continue;
                }
                let programs = Order::ALL.map(|refs| Program {
                    opening,
                    module_first,
                    refs,
                    ..Program::new(turn.clone(), place)
                });
                // The places' own programs are opened so.
                let is_plain = |p: &Program| {
                    let is_last = opening == Opening::Header && !module_first;
                    is_last && p.refs == Order::ContributorFirst
                };
                out.extend(programs.into_iter().filter(|p| !is_plain(p)));
            }
        }
    }
    let nothing = Program::new(Turn::only(Kind::Nothing), Place::Opened);
    out.extend(Rival::all().into_iter().map(|rival| Program {
        rival: Some(rival),
        ..nothing.clone()
    }));
    let subjects = subjects();
    let system = subjects.iter().find(|s| s.head == "System");
    let system = system.expect("a subject of the name");
    for place in Place::all() {
        // F# rejects the probe file's `open System` where that shortens to a
        // namespace of its own (FS0893).
        let rejects_the_open = Place::Container(Container::Namespace, Parent::Enclosing);
        let kinds = Kind::ALL.into_iter().filter(|&kind| {
            place != rejects_the_open && place.holds(kind) && kind.declare(system).is_some()
        });
        out.extend(kinds.map(|kind| Program {
            heads: Heads::System,
            ..Program::new(Turn::only(kind), place)
        }));
    }
    if extent == Extent::Selection {
        // A kind that has a project to itself has fewer heads here, which takes less time.
        let is_alone = |p: &Program| {
            let turn = p.rival.as_ref().map_or(&p.turn, |rival| &rival.turn);
            turn.kinds.len() == 1 && p.heads == Heads::AllButSystem
        };
        for p in out.iter_mut().filter(|p| is_alone(p)) {
            p.heads = Heads::Named;
        }
        out = selection(out, |p| p.together(p.probed(&subjects)));
    }
    out
}

/// How much of a grid is run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Extent {
    /// A [`selection`], whose answers are in the manifest.
    Selection,
    /// The whole of it, by hand.
    All,
}

/// Some of `cases`, which have everything between them that all of them have. What a case has is
/// what `has` gives. Each time, this takes the case that adds the most to those it has taken
/// already. If several add as much, it takes the one that comes first in a scattered order, as
/// neighbours in `cases` are alike.
pub(crate) fn selection<C, T: Eq + Hash>(cases: Vec<C>, has: impl Fn(&C) -> Vec<T>) -> Vec<C> {
    let mut ids: HashMap<T, usize> = HashMap::new();
    let mut id_of = |thing: T| {
        let next = ids.len();
        *ids.entry(thing).or_insert(next)
    };
    let has: Vec<Vec<usize>> = cases
        .iter()
        .map(|case| has(case).into_iter().map(&mut id_of).collect())
        .collect();
    let mut is_had = vec![false; ids.len()];
    let mut is_taken = vec![false; cases.len()];
    let scattered = |i: usize| (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let queue = has.iter().enumerate();
    let mut queue: BinaryHeap<(usize, u64, usize)> =
        queue.map(|(i, has)| (has.len(), scattered(i), i)).collect();
    while let Some((_, order, i)) = queue.pop() {
        let new = has[i].iter().filter(|&&id| !is_had[id]).count();
        // What a case adds only gets less, so no other adds more than it last did.
        if queue.peek().is_some_and(|&(most, ..)| most > new) {
            queue.push((new, order, i));
        } else if new > 0 {
            is_taken[i] = true;
            has[i].iter().for_each(|&id| is_had[id] = true);
        }
    }
    assert!(is_had.iter().all(|&is_had| is_had));
    let cases = cases.into_iter().zip(is_taken);
    let taken = cases.filter(|&(_, is_taken)| is_taken);
    taken.map(|(case, _)| case).collect()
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
        // An attribute would stop every answer where a namespace has the type.
        Kind::Class => vec![
            format!("type {h} ="),
            format!("    new : unit -> {h}"),
            format!("    static member {l} : int"),
        ],
        Kind::Spelled => vec![
            format!("type ``{h}`1`` ="),
            format!("    new : unit -> ``{h}`1``"),
            format!("    static member {l} : int"),
        ],
        Kind::SpelledException => vec![
            format!("exception ``{h}`1`` of int with"),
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

/// A declaration of a probe file that uses a name: a `let` or a `type`, with its
/// attributes.
pub(crate) struct Probe {
    /// What it declares.
    pub(crate) name: String,
    /// The bytes that it takes.
    pub(crate) at: Range<usize>,
}

impl Probe {
    /// Those of `ranges` that are in the probe. `ranges` are in the order of the file.
    pub(crate) fn those_in<'a>(&self, ranges: &'a [TextRange]) -> &'a [TextRange] {
        let is_before = |at: usize| move |range: &TextRange| usize::from(range.start()) < at;
        let first = ranges.partition_point(is_before(self.at.start));
        let ranges = &ranges[first..];
        &ranges[..ranges.partition_point(is_before(self.at.end))]
    }

    /// The probes in `text`, all of whose declarations start at its left margin.
    pub(crate) fn all_in(text: &str) -> Vec<Probe> {
        let mut out: Vec<Probe> = Vec::new();
        let mut at = 0;
        let mut attributes_at = None;
        for line in text.split_inclusive('\n') {
            let declared = ["let ", "type "].iter().find_map(|k| line.strip_prefix(k));
            if line.starts_with("[<") {
                attributes_at = attributes_at.or(Some(at));
            }
            if let Some(declared) = declared {
                let name = declared.split([' ', '(']).next().unwrap_or_default();
                let start = attributes_at.take().unwrap_or(at);
                out.push(Probe {
                    name: name.to_string(),
                    at: start..at,
                });
            }
            at += line.len();
            if let Some(last) = out.last_mut().filter(|_| attributes_at.is_none()) {
                last.at.end = at;
            }
        }
        out
    }
}

/// The files of a program, the probe file last, and where its probes are.
struct Sources {
    files: Vec<(String, String)>,
    probes: Vec<Probe>,
    /// Where the `open` of the module ends, in the probe file.
    module_open: usize,
}

fn sources(p: &Program, subjects: &[Subject]) -> Sources {
    let heads = subjects.iter().enumerate();
    let declared = heads.map(|(i, s)| (p.at(i, s), s));
    let declared = declared.filter(|(kind, _)| *kind != Kind::Nothing);
    let declared: Vec<(Kind, &Subject)> = declared.collect();
    let declares_nothing = p.turn == Turn::only(Kind::Nothing);
    assert_eq!(declared.is_empty(), declares_nothing, "{}", p.label());
    // The declarations, at an indent, when they belong at `place`.
    let at = |place: Place, indent: &str| -> String {
        if p.place != place {
            return String::new();
        }
        declarations(declared.iter().copied())
            .map(|lines| indented(&lines, indent))
            .collect()
    };
    // The same in a signature.
    let exposed = |indent: &str| -> String {
        let declared = declared.iter();
        declared
            .map(|(kind, s)| indented(&signature_of(*kind, s), indent))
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

    let aliases = declared
        .iter()
        .filter(|(kind, _)| *kind == Kind::ModuleAlias);
    let leaves: BTreeSet<&str> = aliases.map(|(_, s)| s.leaf.as_str()).collect();
    if !leaves.is_empty() {
        let mut aliased = format!("module {ALIASED}\n\nlet aliasedAnchor = 1\n");
        aliased.extend(leaves.into_iter().map(leaf_in_a_module));
        files.push(("Aliased.fs".to_string(), aliased));
    }

    let (header, indent) = p.opening.header();
    let inner = format!("{indent}    ");
    let innermost = format!("{inner}    ");
    let mut lib = format!("{header}{indent}let libAnchor = 1\n");
    lib.push_str(&at(Place::Opened, indent));
    if p.place == Place::OpenedPrivate {
        for lines in declarations(declared.iter().copied()) {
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
        Place::SignedExposed | Place::SignedHidden | Place::SignedAuto | Place::SignedAlone => {
            assert_eq!(indent, "", "a signed module is a file's own");
            let mut signature = "module Head.Lib\n\nval libAnchor : int\n".to_string();
            match p.place {
                Place::SignedExposed => {
                    signature.push_str(&exposed(""));
                    lib.push_str(&at(Place::SignedExposed, ""));
                }
                Place::SignedHidden => lib.push_str(&at(Place::SignedHidden, "")),
                Place::SignedAlone => signature.push_str(&exposed("")),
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
    let is_in_the_probe_file = p.opening == Opening::InTheProbeFile;
    if !is_in_the_probe_file {
        files.push(("Lib.fs".to_string(), std::mem::take(&mut lib)));
    }
    if matches!(p.opening, Opening::AfterAnother | Opening::BeforeAnother) {
        let another = "module Head.Another\n\nlet anotherAnchor = 1\n".to_string();
        files.push(("Another.fs".to_string(), another));
    }

    if let Place::Container(container, parent) = p.place {
        for (i, (kind, s)) in declared.iter().enumerate() {
            let path = format!("{}{}", parent.prefix(), s.head);
            let contents = match kind {
                Kind::Module if container == Container::Namespace => {
                    format!("type {}() = class end\n", s.leaf)
                }
                Kind::Module => leaf_in_a_module(&s.leaf),
                _ => format!("type Unrelated{i}() = class end\n"),
            };
            let named = format!("Container{i}.fs");
            files.push(match container {
                Container::FilesModule => (named, format!("module {path}\n\n{contents}")),
                Container::Namespace => (named, format!("namespace {path}\n\n{contents}")),
                Container::FileWithoutAHeader => (format!("{path}.fs"), contents),
            });
        }
    }
    if let Place::SignedAloneIn(parent) = p.place {
        let namespace = match parent.prefix().trim_end_matches('.') {
            "" => "namespace global\n".to_string(),
            path => format!("namespace {path}\n"),
        };
        let signature = format!("{namespace}\n{}", exposed(""));
        files.push(("Signed.fsi".to_string(), signature));
        files.push(("Signed.fs".to_string(), namespace));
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

    // What a `namespace global` block opens, or the `rec` module after the probes.
    let opened_when = |when: When| {
        let rival = p.rival.as_ref().filter(|rival| rival.opened == when);
        let aside = match when {
            When::InAGlobalBlock => p.place == Place::OpenedInGlobalBlock,
            When::AfterInRec => p.place == Place::OpenedAfterInRec,
            When::First | When::Last => false,
        };
        let aside = aside.then(|| "Head.Aside".to_string());
        rival.map(Rival::namespace).or(aside)
    };
    let opened_after = opened_when(When::AfterInRec);
    let (header, indent) = match opened_when(When::InAGlobalBlock) {
        Some(opened) => (
            format!(
                "namespace global\n\nopen {opened}\n\ntype GlobalAnchor() = class end\n\n\
                 namespace Head.Enclosing\n\nmodule Probe =\n"
            ),
            "    ",
        ),
        None => {
            let is_rec = opened_after.is_some() || p.place == Place::OpenedBeforeInRec;
            let rec = if is_rec { "rec " } else { "" };
            (format!("module {rec}Head.Enclosing.Probe\n\n"), "")
        }
    };
    let rival = |when: When| match opened_when(when) {
        Some(namespace) => format!("open {namespace}\n"),
        None => String::new(),
    };
    let mut namespaces = format!(
        "{}open System\nopen {}\n{}",
        rival(When::First),
        head_corpus::OPENED,
        rival(When::Last)
    );
    let (header, indent) = match p.opening {
        Opening::WithTheProbes => {
            let namespaces = std::mem::take(&mut namespaces);
            (
                format!("{header}{namespaces}\nmodule WithTheProbes =\n"),
                "    ",
            )
        }
        _ => (header, indent),
    };
    // Empty unless the module is in this file.
    let mut probe = lib;
    probe.push_str(&at(Place::ThisBefore, ""));
    let (before, module_open) = p.opening.opens();
    probe.push('\n');
    if !p.module_first {
        probe.push_str(&namespaces);
    }
    probe.push_str(before);
    probe.push_str(module_open);
    let module_open = probe.len();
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
    let uses: String = subjects.iter().map(|s| s.probe.as_str()).collect();
    let uses_at = probe.len();
    probe.push_str(&uses);
    if p.place == Place::OpenedBeforeInRec {
        probe.push_str(&module(
            "module Later",
            "laterAnchor",
            &at(Place::OpenedBeforeInRec, "    "),
            "",
        ));
    }
    probe.push_str(&rival(When::AfterInRec));
    // Where what is at `at` ends up, below the header.
    let below = |at: usize| {
        let lines = probe[..at].matches('\n').count() + 1;
        header.len() + at + lines * indent.len()
    };
    // A probe ends with a line, which another need not follow.
    let probes = Probe::all_in(&uses).into_iter().map(|p| Probe {
        name: p.name,
        at: below(uses_at + p.at.start)..below(uses_at + p.at.end - 1) + 1,
    });
    let probes = probes.collect();
    let lines: Vec<String> = probe.lines().map(str::to_string).collect();
    files.push((
        "Probe.fs".to_string(),
        format!("{header}{}", indented(&lines, indent)),
    ));
    Sources {
        files,
        probes,
        module_open: below(module_open),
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
            usize::from(range.start()) >= from && !matches!(res, Resolution::Deferred(_))
        })
        .collect();
    out.sort_by_key(|(range, _)| (range.start(), range.end()));
    out
}

/// The ranges of those of `commits` that name something. The others say that there is
/// nothing of the name.
pub(crate) fn answered(commits: &[(TextRange, Resolution)]) -> Vec<TextRange> {
    let answers = commits.iter();
    let answers = answers.filter(|(_, res)| *res != Resolution::Unresolved);
    answers.map(|&(range, _)| range).collect()
}

/// Those of FCS's `records` in the file `text` that are of the name at `range`. FCS records
/// a type or a module over its whole path, and we may do so at its last name. Anything
/// else has to be recorded over the same range.
///
/// Where a type is constructed, FCS records both the type that is written and the constructor
/// that is called. If the written type is an abbreviation, the constructor belongs to another
/// type, which the name does not mean. So a constructor counts only where it is all there is.
pub(crate) fn records_at<'a>(
    text: &str,
    records: impl IntoIterator<Item = &'a NormalisedProjectUse>,
    range: TextRange,
) -> Vec<&'a NormalisedProjectUse> {
    let (start, end) = (usize::from(range.start()), usize::from(range.end()));
    let is_an_entitys = |u: &NormalisedProjectUse| {
        u.is_constructor || matches!(u.kind.as_deref(), Some("namespace" | "module" | "type"))
    };
    let is_a_last_name = text[..start].ends_with('.') && !text[start..end].contains('.');
    let is_of_it = |u: &&NormalisedProjectUse| {
        let ends_with_it = || {
            is_a_last_name && is_an_entitys(u) && !text[u.start..end].contains(char::is_whitespace)
        };
        u.end == end && (u.start == start || u.start < start && ends_with_it())
    };
    let mut of_it: Vec<_> = records.into_iter().filter(is_of_it).collect();
    if of_it.iter().any(|u| !u.is_constructor) {
        of_it.retain(|u| !u.is_constructor);
    }
    of_it
}

/// Whether the thing that `named` are records of is where FCS finds the rest of the path
/// that begins with the name at `range`.
///
/// FCS records every module of the name in which it looks for the rest of a type's or a
/// pattern's path, and `there` are all its records of the name. If those are of several
/// things, only the one that the rest is in is what the name means. FCS says of the rest what
/// declares it. `entity` is what the thing is called in the metadata, which tells a module from
/// a type beside it.
///
/// FCS may record several things for the rest too: `nameof N.Lf` means every `Lf` in a module
/// `N`. But the answers about one path have to be of one of those. So `answered` gives, for
/// the end of a name that is answered, those of FCS's records that agree with the answer, and
/// the thing has to have one of the next such name's.
pub(crate) fn has_the_rest<'a>(
    text: &str,
    records: &'a [NormalisedProjectUse],
    range: TextRange,
    there: &[&NormalisedProjectUse],
    named: &[&NormalisedProjectUse],
    entity: Option<&str>,
    answered: impl Fn(usize) -> Option<Vec<&'a NormalisedProjectUse>>,
) -> bool {
    let identity = |u: &NormalisedProjectUse| (u.assembly.clone(), u.full_name.clone());
    let end = usize::from(range.end());
    if !text[end..].starts_with('.') || there.iter().all(|u| identity(u) == identity(there[0])) {
        return true;
    }
    // What declares `u`, outermost first.
    let declared_in = |u: &NormalisedProjectUse| -> Vec<String> {
        // FCS gives an active pattern's case nothing that declares it, but a full name that
        // has the pattern after the path of its module.
        if u.kind.as_deref() == Some("activepatterncase") {
            let path = u.full_name.iter().flat_map(|name| name.split(".(|").next());
            return path
                .flat_map(|p| p.split('.'))
                .map(str::to_string)
                .collect();
        }
        let namespace = u.declaring_namespace.iter().flat_map(|ns| ns.split('.'));
        let holders = u.declaring_path.iter().flatten();
        let holders = holders.map(|(name, _)| name.split('`').next().unwrap_or_default());
        namespace.chain(holders).map(str::to_string).collect()
    };
    let is_of_the_path = |c: char| c == '.' || c == '_' || c.is_alphanumeric();
    let rest = text[end..].split(|c| !is_of_the_path(c)).next();
    let rest = rest.unwrap_or_default();
    let dots = rest.match_indices('.').skip(1).map(|(dot, _)| end + dot);
    let ends: Vec<usize> = dots.chain([end + rest.len()]).collect();
    let of_the_rest = ends.iter().find_map(|&at| answered(at)).or_else(|| {
        ends.iter().rev().find_map(|&at| {
            let found: Vec<_> = records.iter().filter(|u| u.end == at).collect();
            (!found.is_empty()).then_some(found)
        })
    });
    of_the_rest.into_iter().flatten().any(|last| {
        let holders = declared_in(last);
        named.iter().any(|u| {
            let around = declared_in(u);
            let holder = holders.get(around.len());
            u.assembly == last.assembly
                && holders.starts_with(&around)
                && holder.is_some_and(|holder| entity.is_none_or(|entity| entity == holder))
        })
    })
}

/// `nameof N.Lf` where the namespaces `A` and `B` both have a module `N` with a module `Lf`.
/// FCS records both of each name. An answer for `N` has to go with the one for `Lf`.
#[test]
fn the_answers_about_one_path_are_of_one_thing() {
    let record = |(start, end): (usize, usize), namespace: &str, within: &[&str], name: &str| {
        let path = within.iter().map(|module| (module.to_string(), 0));
        NormalisedProjectUse {
            name: name.to_string(),
            start,
            end,
            is_from_definition: false,
            decl: None,
            assembly: Some("Library".to_string()),
            full_name: Some([&[namespace], within, &[name]].concat().join(".")),
            kind: Some("module".to_string()),
            generic_arity: Some(0),
            declaring_path: Some(path.collect()),
            declaring_namespace: Some(namespace.to_string()),
            doc_id: None,
            is_constructor: false,
            value_kind: None,
            is_compiler_generated: false,
        }
    };
    let of_n = ["A", "B"].map(|namespace| record((0, 1), namespace, &[], "N"));
    let of_lf = ["A", "B"].map(|namespace| record((2, 4), namespace, &["N"], "Lf"));
    let records = [&of_n[..], &of_lf[..]].concat();
    let range = TextRange::new(0.into(), 1.into());
    let there: Vec<_> = of_n.iter().collect();
    // Whether `N` may be answered with the module of `n`, if `Lf` is answered with that of `lf`.
    let is_right = |n: usize, lf: Option<usize>| {
        let answered = |end| lf.filter(|_| end == 4).map(|lf| vec![&of_lf[lf]]);
        has_the_rest(
            "N.Lf",
            &records,
            range,
            &there,
            &[&of_n[n]],
            Some("N"),
            answered,
        )
    };
    for n in [0, 1] {
        assert!(is_right(n, None));
        assert!(is_right(n, Some(n)));
        assert!(!is_right(n, Some(1 - n)));
    }
}

/// What `res` is called in the metadata, if it is a library's type or module.
pub(crate) fn metadata_name(env: &AssemblyEnv, res: Resolution) -> Option<&str> {
    match res {
        Resolution::Entity(entity) => Some(&env.entity(entity).name),
        _ => None,
    }
}

/// Whether `res` is what FCS's record `u` names.
pub(crate) fn names(
    env: &AssemblyEnv,
    proj: &ResolvedProject,
    paths: &[PathBuf],
    res: Resolution,
    u: &NormalisedProjectUse,
) -> bool {
    has_as_many_parameters(env, res, u) && names_but_for_parameters(env, proj, paths, res, u)
}

/// [`names`], without counting the type parameters of what `res` is.
pub(crate) fn names_but_for_parameters(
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
    assembly_answer_agrees(env, res, &expected) && is_the_very_member(env, res, u)
}

/// Whether what FCS's record `u` names is the member `res`, if it is one, and not another
/// of the same full name. That says neither which overload a member is nor what the
/// metadata calls it, and its documentation comment id says both. FCS gives no id to a type's
/// field, nor to an event that F# declares. Without one, `res` has to be the only member of
/// its name.
fn is_the_very_member(env: &AssemblyEnv, res: Resolution, u: &NormalisedProjectUse) -> bool {
    let Resolution::Member { parent, idx } = res else {
        return true;
    };
    let Some(id) = &u.doc_id else {
        let is_named = |&other: &MemberIndex| {
            env.member_display_name(parent, other) == env.member_display_name(parent, idx)
        };
        return env.member_indices(parent).filter(is_named).count() == 1;
    };
    let chain = env.enclosing_chain(parent).into_iter();
    let holder = chain.fold(None, |within, handle| {
        type_doc_name(env.entity(handle), within.as_ref(), DocIdDialect::FSharp)
    });
    let ids = holder.map(|holder| member_doc_ids(&holder, env.member_at(parent, idx)));
    ids.is_some_and(|ids| ids.contains(id))
}

/// Whether the type that `res` is, or that it is a case of, has as many type parameters as
/// the one that FCS's record `u` names. F# counts a unit of measure among them, for which
/// the metadata has nothing.
fn has_as_many_parameters(env: &AssemblyEnv, res: Resolution, u: &NormalisedProjectUse) -> bool {
    let declaring = u.declaring_path.iter().flatten().next_back();
    let of_declaring = declaring.map(|&(_, arity)| arity);
    let (ty, arity) = match res {
        Resolution::Entity(ty) if u.is_constructor => (ty, of_declaring),
        Resolution::Entity(ty) if !env.is_module(ty) => (ty, u.generic_arity),
        Resolution::UnionCase { union, .. } => (union, of_declaring),
        _ => return true,
    };
    arity == Some(env.entity(ty).generic_parameters.len())
}

/// What a manifest says of `probes`: each in which something is answered, with the text at the
/// range of each answer. Those are `answers`, in the order of the file `text`. No probe has one
/// text twice, so two lists are the same only if the ranges are.
pub(crate) fn listed(text: &str, probes: &[Probe], answers: &[TextRange]) -> String {
    let mut out = Vec::new();
    for probe in probes {
        let names = probe.those_in(answers).iter();
        let names = names.map(|range| &text[usize::from(range.start())..usize::from(range.end())]);
        let names: Vec<&str> = names.collect();
        let distinct: BTreeSet<&str> = names.iter().copied().collect();
        assert_eq!(
            names.len(),
            distinct.len(),
            "{} asks for a name twice",
            probe.name
        );
        if !names.is_empty() {
            out.push(format!("{}({})", probe.name, names.join(" ")));
        }
    }
    out.join(" ")
}

/// What one program gave.
struct Graded {
    /// The names that are answered past the `open` ([`listed`]), by the kind of the head's
    /// declaration ([`Program::listed_under`]).
    answered: String,
    /// How many records FCS has of something in a library, from the first probe on.
    read: usize,
    failures: Vec<String>,
}

fn grade(p: &Program, subjects: &[Subject], refs: &[&Path], env: &AssemblyEnv) -> Graded {
    let Sources {
        files,
        probes,
        module_open,
    } = sources(p, subjects);
    let probes_at = probes[0].at.start;
    let mut failures = Vec::new();
    let tree: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, s)| (n.as_str(), s.as_str()))
        .collect();
    let (_, written) = fixture_tree("own_module_names_grid", &tree);
    let paths: Vec<PathBuf> = written.iter().map(|(path, _)| path.clone()).collect();
    let json = invoke_fcs_dump_project_with_refs(
        &paths.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
        refs,
    );
    let last = files.len() - 1;
    let probe = files[last].1.as_str();
    let program = p.label();
    // The declarations are the cells, so FCS must accept them all; a probe
    // may be an error, and then binds what FCS says it does.
    let end = probes.last().expect("a program has probes").at.end;
    let line_of = |at: usize| probe[..at].matches('\n').count() as u64 + 1;
    let probe_lines = line_of(probes_at)..line_of(end);
    let opens_late = p.place == Place::OpenedAfterInRec
        || p.rival
            .as_ref()
            .is_some_and(|rival| rival.opened == When::AfterInRec);
    let has_no_header = matches!(p.place, Place::Container(Container::FileWithoutAHeader, _));
    let mut kinds = p.turn.kinds.iter();
    let spells_a_name = kinds.any(|k| matches!(k, Kind::Spelled | Kind::SpelledException));
    let is_signed_alone = matches!(p.place, Place::SignedAlone | Place::SignedAloneIn(_));
    for (at, message) in errors(&json) {
        let is_a_probes = at
            .as_ref()
            .is_some_and(|(name, line)| name == "Probe.fs" && probe_lines.contains(line));
        if !is_a_probes
            && !(has_no_header && message.starts_with(NO_HEADER))
            && !(is_signed_alone && is_unimplemented(&message))
            && !(opens_late && message.starts_with(LATE_OPEN))
            && !(spells_a_name && message.starts_with(SPELLED))
        {
            failures.push(format!("{program}: FCS rejects {at:?}: {message}"));
        }
    }
    let fcs = parse_fcs_uses_project(&json, &written);
    let proj = fold(&files, env);
    failures.extend(unmodelled_project_binder_failures(
        &program, &proj, &written, &fcs,
    ));
    let uses: &FileUses = fcs
        .iter()
        .find(|f| f.path.file_name() == paths[last].file_name())
        .expect("FCS reports the probe file");

    let probe_at = |at: usize| {
        let i = probes.partition_point(|p| p.at.start <= at);
        &probes[i.checked_sub(1).expect("a name of a probe")]
    };
    // All that is answered past the `open`, but for operators, which FCS names otherwise.
    let commits = |proj: &ResolvedProject| -> Vec<(TextRange, Resolution)> {
        let mut out = commits(proj, last, module_open);
        out.retain(|(range, _)| {
            let text = &probe[usize::from(range.start())..usize::from(range.end())];
            // FCS says nothing of the arguments of a type that it finds by another number of
            // them.
            text.contains(char::is_alphanumeric)
                && (text != "int" || !records_at(probe, &uses.uses, *range).is_empty())
        });
        out
    };
    let line_at = |at: usize| {
        let start = probe[..at].rfind('\n').map_or(0, |i| i + 1);
        probe[start..].lines().next().unwrap_or_default().trim()
    };
    let ours = commits(&proj);
    // Those of FCS's records at `range` that agree with the answer `res`.
    let agreeing = |range: TextRange, res: Resolution| -> Vec<&NormalisedProjectUse> {
        let records = records_at(probe, &uses.uses, range).into_iter();
        records
            .filter(|u| names(env, &proj, &paths, res, u))
            .collect()
    };
    let answered_at = |end: usize| {
        let answer = ours.iter().find(|(r, _)| usize::from(r.end()) == end);
        answer.map(|&(range, res)| agreeing(range, res))
    };
    for &(range, res) in &ours {
        let records = records_at(probe, &uses.uses, range);
        let is_right = match res {
            // FCS has no record of some names that it finds, so that there is none says nothing.
            Resolution::Unresolved => false,
            _ => {
                let named = agreeing(range, res);
                let entity = metadata_name(env, res);
                let uses = &uses.uses;
                !named.is_empty()
                    && has_the_rest(probe, uses, range, &records, &named, entity, answered_at)
            }
        };
        if !is_right {
            let at = usize::from(range.start());
            failures.push(format!(
                "{program}: `{}` in `{}`: we commit {res:?}, FCS binds [{}]",
                &probe[at..usize::from(range.end())],
                line_at(at),
                records
                    .iter()
                    .map(|u| render_fcs(Some(u)))
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }
    }

    // The names that the subjects are about: none that a probe binds, nor `nameof`.
    let mut asked = answered(&ours);
    asked.retain(|range| {
        let at = usize::from(range.start());
        let text = &probe[at..usize::from(range.end())];
        (probes_at..end).contains(&at)
            && !["x", "y", "int", "nameof"].contains(&text)
            && text != probe_at(at).name
    });
    let read = uses.uses.iter().filter(|u| {
        let is_a_librarys = u.assembly.is_some() && u.decl.is_none();
        is_a_librarys && u.start >= probes_at
    });
    let mut answered: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut rest = probes.as_slice();
    for (i, s) in subjects.iter().enumerate() {
        let (of_it, others) = rest.split_at(Probe::all_in(&s.probe).len());
        rest = others;
        let names = listed(probe, of_it, &asked);
        if !names.is_empty() {
            let kind = format!("{:?}", p.listed_under(i, s));
            answered.entry(kind).or_default().push(names);
        }
    }
    let answered = answered.iter();
    let answered = answered.map(|(kind, names)| format!("{kind}: {}", names.join(" ")));
    Graded {
        answered: answered.collect::<Vec<_>>().join("; "),
        read: read.count(),
        failures,
    }
}

/// The library that the cases of `extent` use, built: this grid's namespaces,
/// `own_module_contest_grid`'s and `own_module_cases`'.
pub(crate) fn library(extent: Extent) -> &'static Path {
    static SELECTION: OnceLock<PathBuf> = OnceLock::new();
    static ALL: OnceLock<PathBuf> = OnceLock::new();
    let (built, fixture) = match extent {
        Extent::Selection => (&SELECTION, "own_module_grids_env"),
        Extent::All => (&ALL, "own_module_grids_all_env"),
    };
    built.get_or_init(|| {
        let source = format!(
            "{}\n{}{}",
            Rival::library(&programs(extent), &subjects()),
            crate::own_module_contest_grid::library_source(extent),
            crate::own_module_cases::LIBRARY,
        );
        build_own_module_library(fixture, &source)
    })
}

/// The members and union cases of the libraries `dlls` that the reader can't make out. Panics
/// if it lacks more than that, such as a whole type. A grid wouldn't notice on its own that
/// something of its library is missing, if no name was answered with that anyway.
pub(crate) fn unread_members(dlls: &[&Path]) -> String {
    let mut unread = BTreeSet::new();
    for dll in dlls {
        let bytes = std::fs::read(dll).unwrap_or_else(|e| panic!("read {dll:?}: {e}"));
        let assembly = Ecma335Assembly::parse(&bytes).expect("parse a grid's library");
        let index = assembly.existence_index().expect("index a grid's library");
        let is_read = matches!(index.pickle, PickleLayer::Read { .. });
        assert!(is_read, "the F# signature of {dll:?} is not read");
        let (types, skipped) = assembly
            .enumerate_type_defs_with_skips()
            .expect("read the types of a grid's library");
        assert_eq!(skipped, AssemblyProjectionSkips::default(), "in {dll:?}");
        let types = types.iter().map(|ty| (ty.namespace.join("."), ty));
        let mut types: Vec<(String, &Entity)> = types.collect();
        while let Some((within, ty)) = types.pop() {
            let path = format!("{within}.{}", ty.name);
            let skipped = ty.skipped_members.iter();
            unread.extend(skipped.map(|member| format!("{path}.{}", member.name)));
            if ty.kind == EntityKind::Union && ty.union_cases == UnionCases::Unknowable {
                unread.insert(format!("{path}.(its cases)"));
            }
            types.extend(ty.nested_types.iter().map(|nested| (path.clone(), nested)));
        }
    }
    unread.into_iter().collect::<Vec<_>>().join(" ")
}

/// A selection of the projects held to FCS, and what they answer to the manifest.
#[test]
fn a_name_past_an_opened_project_module_is_fcs_answer() {
    let (answers, input) = run(Extent::Selection);
    let entries = answers.into_iter().chain([("(input)".to_string(), input)]);
    let manifest = Manifest::from_keyed(entries).expect("manifest entries");
    check_manifest(
        "own_module_names_grid",
        &manifest,
        &regenerate("own_module_names_grid::"),
    );
}

/// Every project held to FCS.
#[test]
#[ignore = "minutes of FCS time; run with --ignored --nocapture"]
fn every_name_past_an_opened_project_module_is_fcs_answer() {
    let (answers, input) = run(Extent::All);
    let answers = answers.iter().map(|(_, names)| names.matches('(').count());
    eprintln!("{input}; {} probes are answered", answers.sum::<usize>());
}

/// What the projects of `extent` answer, by [`Program::label`], and what they are. Panics if
/// an answer is not FCS's.
fn run(extent: Extent) -> (Vec<(String, String)>, String) {
    let (contributor, decoy) = ensure_head_corpus_built();
    let core = ensure_fsharp_core_dll();
    let runtime = ensure_system_runtime_dll();
    let netstandard = runtime
        .parent()
        .expect("the reference pack's directory")
        .join("netstandard.dll");
    let subjects = subjects();
    let corpus = &subjects[..subjects.len() - NAMED.len()];
    assert!(corpus.iter().all(Subject::is_in_the_corpus));
    let programs = programs(extent);
    let library = library(extent);
    // `own_module_contest_grid` asks the same of `library`.
    assert_eq!(unread_members(&[contributor, decoy]), "");
    let refs_of = |p: &Program| -> Vec<&Path> {
        let mut refs = match p.refs {
            Order::ContributorFirst => vec![contributor, decoy],
            Order::DecoyFirst => vec![decoy, contributor],
        };
        refs.extend((p.rival.is_some() || p.opening.brings_a_namespace()).then_some(library));
        refs
    };
    let mut envs: Vec<(Vec<&Path>, AssemblyEnv)> = Vec::new();
    for p in &programs {
        let refs = refs_of(p);
        if !envs.iter().any(|(of, _)| *of == refs) {
            let mut dlls: Vec<&Path> = vec![&core, &runtime, &netstandard];
            dlls.extend(&refs);
            let env = env_of(&dlls);
            envs.push((refs, env));
        }
    }
    let graded = par_map(programs.len(), |i| {
        let p = &programs[i];
        let refs = refs_of(p);
        let (_, env) = envs
            .iter()
            .find(|(of, _)| *of == refs)
            .expect("an env per reference list");
        grade(p, p.probed(&subjects), &refs, env)
    });
    assert_none(graded.iter().flat_map(|g| &g.failures));
    let read: usize = graded.iter().map(|g| g.read).sum();
    let asked = format!("{} projects of {} heads", programs.len(), subjects.len());
    let asked = format!("{asked}; F# records {read} uses of a library's names");
    let answers = programs.iter().zip(graded);
    let answers = answers.filter(|(_, g)| !g.answered.is_empty());
    let answers = answers.map(|(p, g)| (p.label(), g.answered));
    (answers.collect(), asked)
}

/// Panics with the first of `failures` if there are any, wrong answers before the others.
pub(crate) fn assert_none<'a>(failures: impl Iterator<Item = &'a String>) {
    let mut failures: Vec<&str> = failures.map(String::as_str).collect();
    failures.sort_by_key(|failure| !failure.contains("we commit"));
    let first = failures[..failures.len().min(40)].join("\n");
    let all = failures.len();
    assert!(all == 0, "{all} failures, the first of them:\n{first}");
}
