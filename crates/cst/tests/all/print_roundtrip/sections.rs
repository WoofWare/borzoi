//! A file's namespace sections that clash with each other: how FCS's checker
//! combines them, transcribed ([`reference`]) and held to FCS cell by cell at
//! every version, and how many of the files FCS refuses the tree builds
//! ([`BUILT_THOUGH_REFUSED`], #1432).
//!
//! FCS checks each section's declarations as a list of their own, and then
//! folds the section into what the file has declared so far
//! (`CombineCcuContentFragments` in `TypedTreeOps.Remapping.fs`, called from
//! `TcModuleOrNamespaceElementsNonMutRec`'s `NamespaceFragment` case in
//! `CheckDeclarations.fs`). A section `namespace A.B` is a namespace `B` in a
//! namespace `A`; two namespaces of one name merge, and any other two
//! entities of one name in one namespace clash, by their kinds: a namespace
//! and a module (FS0247), a namespace and a type (FS3889, or FS0247 from the
//! compiler that grades the versions below 8.0, which predates FS3889), two
//! types (FS0249), two modules (FS0248), a module and a type (FS0250). The
//! name compared is the entity's logical name: a type's holds its number of
//! type parameters, an exception's is its own and not `XException`, and a
//! module's is `XModule` where its own section declares a type `X` without
//! type parameters or an attribute suffixes it. A module abbreviation and a
//! union case are no entities.
//!
//! A `namespace global` section is not folded in: its declarations are
//! checked, as one list's are, against everything the file has put at its
//! root so far, the namespaces earlier sections named among them, and a
//! clash is FS0037. That check reads compiled names too (what `CompiledName`
//! gives a type, `XException` for an exception being declared) and a
//! module's name without its suffix. A named section after a global one is
//! folded in as any other, so a namespace `X` after a global type `X` is
//! FS3889 and before it FS0037.
//!
//! The cells ([`cells`]) are files of one, two and three sections, each
//! section a name, whether it is recursive, and what it declares
//! ([`Contents`]: nothing, `()`, each kind of the in-list table that a
//! namespace takes, [`super::duplicates::kinds`], a type beside a module of
//! its name, and the attributes that name a type or suffix a module passed
//! their argument by name, beside one of each that does neither and that
//! the tree cannot tell from them). Two sections take each of [`NAME_PAIRS`], every
//! pair of recursive flags, and every pair of contents, but that a section
//! which is in the cell for its namespace's name takes one of
//! [`NAMESAKE_CONTENTS`]; one section takes every name; three take every
//! triple of [`THREE`]. Each cell's names are its own ([`Names::of`]), so
//! that cells can share a file.
//!
//! FCS reports a clash below a root namespace only at the end of the file,
//! and not at all once it has reported another error
//! ([`a_clash_below_a_root_namespace_hides_behind_another_error`]), so a
//! cell's errors are read from a file of other cells only where that cannot
//! hide one ([`files`]): the cells the reference accepts share files that
//! must draw no error at all; a cell of two sections the reference refuses
//! shares a file with others under its own pair of names, whose clashes are
//! all at the root or all below it, and is checked alone too at one version
//! of each compiler ([`ALONE`]), where both readings must be the
//! reference's; and a cell of three it refuses is checked alone. For the
//! same reason only a cell of up to two sections must draw exactly the
//! reference's codes: one of three must draw some of them and no other.
//!
//! The tree's side is pinned at what it does today: it builds every cell,
//! so [`BUILT_THOUGH_REFUSED`] is every class of [`CENSUS`] that FCS
//! refuses.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use borzoi_print::names::{EntityPath, LongIdent};
use borzoi_print::print_impl_file;
use borzoi_print::tree::{
    Args, Attribute, AttributeArgs, Const, Expr, ImplFile, ModuleBody, ModuleDecl, Namespace,
    NamespaceName, RecDecls, TypeDefn, TypeRepr,
};
use borzoi_print::vec::Vec1;
use borzoi_print::version::{
    DefaultVersion, LanguageVersion, Preview, V4_6, V4_7, V5_0, V6_0, V7_0, V8_0, V9_0, V10_0,
    V11_0, Version,
};
use proptest::prelude::*;

use super::check::check_standalone_errors;
use super::duplicates::{
    entity, exception, ident, int, kinds, list_of_a, module, module_suffix, module_suffix_flags,
    named_attribute, string_attribute, types, union,
};
use super::one_list;
use crate::common::par_map;

/// The names one section's declarations and its namespace's path use.
struct Names {
    /// Namespaces.
    p: String,
    q: String,
    /// The name the cell's sections may share, as an entity's or a
    /// namespace's.
    x: String,
    /// Names of the section's own: a second type's, a type's that
    /// `CompiledName` renames, and a module's value's.
    y: String,
    z: String,
    v: String,
}

impl Names {
    /// The names of section `slot` of cell `cell`. No two cells share a
    /// name, and two sections of a cell share `P`, `Q` and `X`.
    fn of(cell: usize, slot: usize) -> Names {
        Names {
            p: format!("P{cell}"),
            q: format!("Q{cell}"),
            x: format!("X{cell}"),
            y: format!("Y{cell}_{slot}"),
            z: format!("Z{cell}_{slot}"),
            v: format!("v{cell}_{slot}"),
        }
    }

    /// The names [`kinds`] gives its declarations at index `i`.
    fn of_the_list_table(i: usize) -> Names {
        Names {
            p: "P".to_owned(),
            q: "Q".to_owned(),
            x: "X".to_owned(),
            y: format!("Y{i}"),
            z: format!("Z{i}"),
            v: format!("v{i}"),
        }
    }
}

/// What a section is named, over its cell's [`Names`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Name {
    Global,
    P,
    Q,
    PQ,
    PX,
    QInPX,
    PXModule,
    PXException,
    X,
    XQ,
    XModule,
    XException,
}

impl Name {
    const ALL: [Name; 12] = [
        Name::Global,
        Name::P,
        Name::Q,
        Name::PQ,
        Name::PX,
        Name::QInPX,
        Name::PXModule,
        Name::PXException,
        Name::X,
        Name::XQ,
        Name::XModule,
        Name::XException,
    ];

    /// The namespace's path, or `None` for the global namespace.
    fn path(self, n: &Names) -> Option<Vec<String>> {
        let (p, q, x) = (n.p.clone(), n.q.clone(), n.x.clone());
        Some(match self {
            Name::Global => return None,
            Name::P => vec![p],
            Name::Q => vec![q],
            Name::PQ => vec![p, q],
            Name::PX => vec![p, x],
            Name::QInPX => vec![p, x, q],
            Name::PXModule => vec![p, format!("{x}Module")],
            Name::PXException => vec![p, format!("{x}Exception")],
            Name::X => vec![x],
            Name::XQ => vec![x, q],
            Name::XModule => vec![format!("{x}Module")],
            Name::XException => vec![format!("{x}Exception")],
        })
    }
}

/// What a section declares, over its [`Names`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Contents {
    Nothing,
    /// `()`, the one value a namespace holds.
    Unit,
    UnionX,
    AbbreviationX,
    GenericX,
    YAndX,
    CaseX,
    ExceptionX,
    ModuleX,
    ModuleAbbrevX,
    UnionXException,
    ModuleXModule,
    SuffixedModuleX,
    CompiledNameX,
    /// A type and a module of its name, which the type suffixes.
    UnionXAndModuleX,
    /// `CompilationRepresentation` passed `ModuleSuffix` by name.
    NamedSuffixedModuleX,
    /// `CompilationRepresentation` passed flags that suffix nothing.
    UnsuffixedModuleX,
    /// `CompiledName` passed its name by name.
    NamedCompiledNameX,
    /// A type that `System.Obsolete`, which renames nothing, is passed `X`.
    ObsoleteX,
}

/// `CompilationRepresentationFlags.None`, flags that suffix no module.
fn no_flags<V: Version>() -> Expr<V> {
    Expr::Name(LongIdent(Vec1::new(
        ident("CompilationRepresentationFlags"),
        vec![ident("None")],
    )))
}

impl Contents {
    const ALL: [Contents; 19] = [
        Contents::Nothing,
        Contents::Unit,
        Contents::UnionX,
        Contents::AbbreviationX,
        Contents::GenericX,
        Contents::YAndX,
        Contents::CaseX,
        Contents::ExceptionX,
        Contents::ModuleX,
        Contents::ModuleAbbrevX,
        Contents::UnionXException,
        Contents::ModuleXModule,
        Contents::SuffixedModuleX,
        Contents::CompiledNameX,
        Contents::UnionXAndModuleX,
        Contents::NamedSuffixedModuleX,
        Contents::UnsuffixedModuleX,
        Contents::NamedCompiledNameX,
        Contents::ObsoleteX,
    ];

    /// The kind of [`kinds`] this is the one declaration of, if it is one.
    fn kind(self) -> Option<&'static str> {
        Some(match self {
            Contents::Nothing
            | Contents::Unit
            | Contents::UnionXAndModuleX
            | Contents::NamedSuffixedModuleX
            | Contents::UnsuffixedModuleX
            | Contents::NamedCompiledNameX
            | Contents::ObsoleteX => return None,
            Contents::UnionX => "union X",
            Contents::AbbreviationX => "abbreviation X",
            Contents::GenericX => "type X<'a>",
            Contents::YAndX => "type Y and X",
            Contents::CaseX => "union with case X",
            Contents::ExceptionX => "exception X",
            Contents::ModuleX => "module X",
            Contents::ModuleAbbrevX => "module X = List",
            Contents::UnionXException => "union XException",
            Contents::ModuleXModule => "module XModule",
            Contents::SuffixedModuleX => "ModuleSuffix module X",
            Contents::CompiledNameX => "CompiledName X type",
        })
    }

    fn declares<V: Version>(self, n: &Names) -> Vec<ModuleDecl<V>> {
        let x = n.x.as_str();
        let union_x = || types(vec![(x, vec![], union(&["A", "B"]))]);
        let module_x = || module(x, Vec::new(), &n.v);
        // A type of the section's own name that `attribute` marks.
        let marked_z = |attribute: Attribute<V>| {
            let z = TypeDefn::new(
                vec![attribute],
                None,
                entity(&n.z),
                Vec::new(),
                union(&["A"]),
            );
            ModuleDecl::Types(Vec1::new(z.expect("a definition"), Vec::new()))
        };
        match self {
            Contents::Nothing => Vec::new(),
            Contents::Unit => vec![ModuleDecl::Expr(Expr::Const(Const::Unit))],
            Contents::UnionX => vec![union_x()],
            Contents::AbbreviationX => vec![types(vec![(x, vec![], TypeRepr::Abbrev(int()))])],
            Contents::GenericX => vec![types(vec![(x, vec!["a"], list_of_a())])],
            Contents::YAndX => vec![types(vec![
                (&n.y, vec![], union(&["B"])),
                (x, vec![], union(&["A"])),
            ])],
            Contents::CaseX => vec![types(vec![(&n.y, vec![], union(&[x]))])],
            Contents::ExceptionX => vec![exception(x)],
            Contents::ModuleX => vec![module_x()],
            Contents::ModuleAbbrevX => vec![ModuleDecl::ModuleAbbrev {
                name: ident(x),
                target: LongIdent::single(ident("List")),
            }],
            Contents::UnionXException => {
                vec![types(vec![(
                    &format!("{x}Exception"),
                    vec![],
                    union(&["A"]),
                )])]
            }
            Contents::ModuleXModule => vec![module(&format!("{x}Module"), Vec::new(), &n.v)],
            Contents::SuffixedModuleX => vec![module(x, vec![module_suffix()], &n.v)],
            Contents::CompiledNameX => vec![marked_z(string_attribute(&["CompiledName"], x))],
            Contents::UnionXAndModuleX => vec![union_x(), module_x()],
            Contents::NamedSuffixedModuleX => {
                let flags =
                    named_attribute("CompilationRepresentation", "flags", module_suffix_flags());
                vec![module(x, vec![flags], &n.v)]
            }
            Contents::UnsuffixedModuleX => {
                let unsuffixed = Attribute {
                    name: LongIdent::single(ident("CompilationRepresentation")),
                    args: AttributeArgs::Value(no_flags()),
                };
                vec![module(x, vec![unsuffixed], &n.v)]
            }
            Contents::NamedCompiledNameX => {
                let name = Expr::Const(Const::String(x.to_owned()));
                vec![marked_z(named_attribute(
                    "CompiledName",
                    "compiledName",
                    name,
                ))]
            }
            Contents::ObsoleteX => vec![marked_z(string_attribute(&["System", "Obsolete"], x))],
        }
    }
}

/// One `namespace` section of a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Section {
    name: Name,
    is_rec: bool,
    contents: Contents,
}

impl Section {
    /// The section as the tree holds it, as section `slot` of cell `cell`.
    /// Each is one FCS accepts alone, which the cells of one section hold.
    fn build<V: Version>(self, cell: usize, slot: usize) -> Namespace<V> {
        let n = Names::of(cell, slot);
        let list = one_list(self.contents.declares(&n));
        let body = if self.is_rec {
            ModuleBody::Rec(RecDecls::new(list).expect("a recursive group F# admits"))
        } else {
            ModuleBody::NonRec(list)
        };
        let name = match self.name.path(&n) {
            None => NamespaceName::Global,
            Some(path) => {
                let segments = path.iter().map(|s| entity(s)).collect();
                NamespaceName::Named(EntityPath(Vec1::from_vec(segments).expect("a segment")))
            }
        };
        Namespace::new(name, body).expect("a section that holds no value")
    }
}

/// The containers: what a cell's sections are to each other.
const ONE_SECTION: &str = "one section";
const ONE_NAMESPACE: &str = "two sections of one namespace";
const TWO_GLOBAL: &str = "two global sections";
const NAMED_AS_ENTITY: &str = "a namespace named as an entity of its parent's";
const BESIDE_GLOBAL: &str = "a root namespace named as an entity of a global section's";
const UNRELATED: &str = "unrelated namespaces";
const THREE_SECTIONS: &str = "three sections";

/// The containers every cell of which FCS accepts: the controls.
const MUST_ACCEPT: [&str; 2] = [ONE_SECTION, UNRELATED];

const CONTAINERS: [&str; 7] = [
    ONE_SECTION,
    ONE_NAMESPACE,
    TWO_GLOBAL,
    NAMED_AS_ENTITY,
    BESIDE_GLOBAL,
    UNRELATED,
    THREE_SECTIONS,
];

/// Which of two sections is in its cell for its namespace's name alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Namesake {
    Neither,
    First,
    Second,
}

/// What a section declares that is in its cell for its namespace's name: FCS
/// keeps its declarations a namespace below the entities of that name, so it
/// declares nothing, a value, or a type of the very name.
const NAMESAKE_CONTENTS: [Contents; 3] = [Contents::Nothing, Contents::Unit, Contents::UnionX];

/// The names two sections take, in order, by container, and which of the
/// two is there for its name ([`NAMESAKE_CONTENTS`]). A namespace named as
/// an entity is named `X`, or one of the spellings F# derives from it,
/// directly or with a namespace of its own beneath it.
const NAME_PAIRS: [(&str, Name, Name, Namesake); 23] = [
    (ONE_NAMESPACE, Name::P, Name::P, Namesake::Neither),
    (ONE_NAMESPACE, Name::PQ, Name::PQ, Namesake::Neither),
    (TWO_GLOBAL, Name::Global, Name::Global, Namesake::Neither),
    (NAMED_AS_ENTITY, Name::PX, Name::P, Namesake::First),
    (NAMED_AS_ENTITY, Name::P, Name::PX, Namesake::Second),
    (NAMED_AS_ENTITY, Name::QInPX, Name::P, Namesake::First),
    (NAMED_AS_ENTITY, Name::P, Name::QInPX, Namesake::Second),
    (NAMED_AS_ENTITY, Name::PXModule, Name::P, Namesake::First),
    (NAMED_AS_ENTITY, Name::P, Name::PXModule, Namesake::Second),
    (NAMED_AS_ENTITY, Name::PXException, Name::P, Namesake::First),
    (
        NAMED_AS_ENTITY,
        Name::P,
        Name::PXException,
        Namesake::Second,
    ),
    (BESIDE_GLOBAL, Name::X, Name::Global, Namesake::First),
    (BESIDE_GLOBAL, Name::Global, Name::X, Namesake::Second),
    (BESIDE_GLOBAL, Name::XQ, Name::Global, Namesake::First),
    (BESIDE_GLOBAL, Name::Global, Name::XQ, Namesake::Second),
    (BESIDE_GLOBAL, Name::XModule, Name::Global, Namesake::First),
    (BESIDE_GLOBAL, Name::Global, Name::XModule, Namesake::Second),
    (
        BESIDE_GLOBAL,
        Name::XException,
        Name::Global,
        Namesake::First,
    ),
    (
        BESIDE_GLOBAL,
        Name::Global,
        Name::XException,
        Namesake::Second,
    ),
    (UNRELATED, Name::P, Name::Q, Namesake::Neither),
    (UNRELATED, Name::PX, Name::Q, Namesake::First),
    (UNRELATED, Name::P, Name::Global, Namesake::Neither),
    (UNRELATED, Name::Global, Name::P, Namesake::Neither),
];

/// The sections three of which make a cell: a type in the global namespace,
/// a type and a module in one named one, an empty namespace named as them
/// beneath that one and at the root, and a type in a namespace none of the
/// others names.
const THREE: [(Name, Contents); 6] = [
    (Name::Global, Contents::UnionX),
    (Name::P, Contents::UnionX),
    (Name::P, Contents::ModuleX),
    (Name::PX, Contents::Nothing),
    (Name::X, Contents::Nothing),
    (Name::Q, Contents::UnionX),
];

/// A file of sections, over names of its own.
#[derive(Clone, Debug)]
struct Cell {
    container: &'static str,
    sections: Vec<Section>,
    /// The cell's place in [`cells`], which its names are spelled from.
    index: usize,
}

impl Cell {
    fn build<V: Version>(&self) -> Vec<Namespace<V>> {
        let section = |(slot, s): (usize, &Section)| s.build(self.index, slot);
        self.sections.iter().enumerate().map(section).collect()
    }
}

/// Every cell.
fn cells() -> Vec<Cell> {
    let mut out: Vec<Cell> = Vec::new();
    let mut push = |container, sections| {
        let index = out.len();
        out.push(Cell {
            container,
            sections,
            index,
        });
    };
    let section = |name, is_rec, contents| Section {
        name,
        is_rec,
        contents,
    };
    for name in Name::ALL {
        for is_rec in [false, true] {
            for contents in Contents::ALL {
                push(ONE_SECTION, vec![section(name, is_rec, contents)]);
            }
        }
    }
    for (container, first, second, namesake) in NAME_PAIRS {
        let contents = |is_namesake: bool| {
            if is_namesake {
                NAMESAKE_CONTENTS.to_vec()
            } else {
                Contents::ALL.to_vec()
            }
        };
        for first_rec in [false, true] {
            for second_rec in [false, true] {
                for a in contents(namesake == Namesake::First) {
                    for b in contents(namesake == Namesake::Second) {
                        let sections =
                            vec![section(first, first_rec, a), section(second, second_rec, b)];
                        push(container, sections);
                    }
                }
            }
        }
    }
    let of_three = |(name, contents): (Name, Contents)| section(name, false, contents);
    for a in THREE {
        for b in THREE {
            for c in THREE {
                push(THREE_SECTIONS, vec![of_three(a), of_three(b), of_three(c)]);
            }
        }
    }
    out
}

/// The text FCS grades for `sections`: each printed as a file of its own, so
/// that a file the tree does not build has one too.
fn text<V: Version>(sections: &[Namespace<V>]) -> String {
    let alone = |s: &Namespace<V>| ImplFile::Namespaces(Vec1::new(s.clone(), Vec::new()));
    sections
        .iter()
        .map(|s| print_impl_file(&alone(s)))
        .collect()
}

/// The file the tree builds of `sections`, if it builds one. It builds
/// every one (#1432).
fn tree_file<V: Version>(sections: Vec<Namespace<V>>) -> Option<ImplFile<V>> {
    Some(ImplFile::Namespaces(
        Vec1::from_vec(sections).expect("a section"),
    ))
}

/// Which of a type's or module's names a module suffixes itself beside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Suffixing {
    /// The types of the module's own section.
    OwnSection,
    /// The types of every section of the file.
    WholeFile,
    /// None.
    Never,
}

/// The code FCS reports for each kind of clash.
#[derive(Clone, Copy, Debug)]
struct Codes {
    namespace_and_module: i64,
    /// From F# 8.0, and below it.
    namespace_and_type: (i64, i64),
    two_types: i64,
    two_modules: i64,
    module_and_type: i64,
    in_the_global_namespace: i64,
}

/// FCS's rules for a file's sections, each a field [`ablations`] changes to
/// show that some cell tells the two readings apart.
#[derive(Clone, Copy, Debug)]
struct Rules {
    /// A type's name among its namespace's entities holds its number of
    /// type parameters.
    arity_in_a_type_name: bool,
    /// Folding a section in compares what `CompiledName` names a type too.
    folding_reads_compiled_names: bool,
    /// Folding a section in compares an exception by `XException`, not `X`.
    folding_reads_an_exception_as_compiled: bool,
    suffixing: Suffixing,
    /// `CompilationRepresentation(ModuleSuffix)` suffixes a module.
    an_attribute_suffixes: bool,
    /// `CompilationRepresentation` suffixes a module passed `ModuleSuffix`
    /// by name as it does by position.
    named_flags_suffix: bool,
    /// `CompilationRepresentation` suffixes a module whatever its flags.
    any_flags_suffix: bool,
    /// `CompiledName` names a type passed its name by name as it does by
    /// position.
    a_named_name_renames: bool,
    /// `System.Obsolete` names a type as `CompiledName` does.
    obsolete_renames: bool,
    a_module_abbreviation_is_a_module: bool,
    a_union_case_is_a_type: bool,
    /// `namespace A.B` is `B` in `A`, not one namespace `A.B`.
    a_path_nests: bool,
    /// Every namespace of a path can clash, not its last alone.
    every_segment_clashes: bool,
    /// A section declaring nothing still declares its namespaces.
    an_empty_section_declares_its_namespaces: bool,
    /// A global section's declaration is checked against what `CompiledName`
    /// names a type before it.
    global_reads_compiled_names: bool,
    /// A global section's module is checked against the modules before it
    /// by its name without its suffix.
    global_reads_unsuffixed_names: bool,
    /// A global section's declaration is checked against the namespaces
    /// earlier sections named at the root.
    global_sees_namespaces: bool,
    /// A global section's exception `X` is checked as `XException` too.
    global_checks_an_exception_as_compiled: bool,
    codes: Codes,
}

fn fcs_rules() -> Rules {
    Rules {
        arity_in_a_type_name: true,
        folding_reads_compiled_names: false,
        folding_reads_an_exception_as_compiled: false,
        suffixing: Suffixing::OwnSection,
        an_attribute_suffixes: true,
        named_flags_suffix: true,
        any_flags_suffix: false,
        a_named_name_renames: true,
        obsolete_renames: false,
        a_module_abbreviation_is_a_module: false,
        a_union_case_is_a_type: false,
        a_path_nests: true,
        every_segment_clashes: true,
        an_empty_section_declares_its_namespaces: true,
        global_reads_compiled_names: true,
        global_reads_unsuffixed_names: true,
        global_sees_namespaces: true,
        global_checks_an_exception_as_compiled: true,
        codes: Codes {
            namespace_and_module: 247,
            namespace_and_type: (3889, 247),
            two_types: 249,
            two_modules: 248,
            module_and_type: 250,
            in_the_global_namespace: 37,
        },
    }
}

/// [`fcs_rules`] with one rule changed, each named.
fn ablations() -> Vec<(&'static str, Rules)> {
    let fcs = fcs_rules();
    let codes = |codes| Rules { codes, ..fcs };
    vec![
        (
            "a generic type is named without its arity",
            Rules {
                arity_in_a_type_name: false,
                ..fcs
            },
        ),
        (
            "folding reads compiled names",
            Rules {
                folding_reads_compiled_names: true,
                ..fcs
            },
        ),
        (
            "folding reads an exception as XException",
            Rules {
                folding_reads_an_exception_as_compiled: true,
                ..fcs
            },
        ),
        (
            "a type of any section suffixes a module",
            Rules {
                suffixing: Suffixing::WholeFile,
                ..fcs
            },
        ),
        (
            "no type suffixes a module",
            Rules {
                suffixing: Suffixing::Never,
                ..fcs
            },
        ),
        (
            "no attribute suffixes a module",
            Rules {
                an_attribute_suffixes: false,
                ..fcs
            },
        ),
        (
            "flags passed by name suffix no module",
            Rules {
                named_flags_suffix: false,
                ..fcs
            },
        ),
        (
            "any flags suffix a module",
            Rules {
                any_flags_suffix: true,
                ..fcs
            },
        ),
        (
            "a name passed by name names no type",
            Rules {
                a_named_name_renames: false,
                ..fcs
            },
        ),
        (
            "Obsolete names a type",
            Rules {
                obsolete_renames: true,
                ..fcs
            },
        ),
        (
            "a module abbreviation is a module",
            Rules {
                a_module_abbreviation_is_a_module: true,
                ..fcs
            },
        ),
        (
            "a union case is a type",
            Rules {
                a_union_case_is_a_type: true,
                ..fcs
            },
        ),
        (
            "a dotted name is one namespace",
            Rules {
                a_path_nests: false,
                ..fcs
            },
        ),
        (
            "only a path's last namespace clashes",
            Rules {
                every_segment_clashes: false,
                ..fcs
            },
        ),
        (
            "an empty section declares no namespace",
            Rules {
                an_empty_section_declares_its_namespaces: false,
                ..fcs
            },
        ),
        (
            "a global section reads no compiled name",
            Rules {
                global_reads_compiled_names: false,
                ..fcs
            },
        ),
        (
            "a global section reads no unsuffixed name",
            Rules {
                global_reads_unsuffixed_names: false,
                ..fcs
            },
        ),
        (
            "a global section sees no namespace",
            Rules {
                global_sees_namespaces: false,
                ..fcs
            },
        ),
        (
            "a global section checks an exception by its name alone",
            Rules {
                global_checks_an_exception_as_compiled: false,
                ..fcs
            },
        ),
        (
            "a namespace and a module clash as a namespace and a type",
            codes(Codes {
                namespace_and_module: 3889,
                ..fcs.codes
            }),
        ),
        (
            "a namespace and a type clash as FS3889 at every version",
            codes(Codes {
                namespace_and_type: (3889, 3889),
                ..fcs.codes
            }),
        ),
        (
            "a namespace and a type clash as FS0247 at every version",
            codes(Codes {
                namespace_and_type: (247, 247),
                ..fcs.codes
            }),
        ),
        (
            "two types clash as a module and a type",
            codes(Codes {
                two_types: 250,
                ..fcs.codes
            }),
        ),
        (
            "two modules clash as a module and a type",
            codes(Codes {
                two_modules: 250,
                ..fcs.codes
            }),
        ),
        (
            "a module and a type clash as two types",
            codes(Codes {
                module_and_type: 249,
                ..fcs.codes
            }),
        ),
        (
            "a global section's clash is two types'",
            codes(Codes {
                in_the_global_namespace: 249,
                ..fcs.codes
            }),
        ),
    ]
}

/// An entity as FCS keeps one in a namespace's table.
#[derive(Clone, Debug)]
enum Entity {
    /// A type or an exception. `logical` is its name, with `` ` `` and the
    /// number of its type parameters when it has some; `compiled` is the
    /// name `CompiledName` gives it.
    Type {
        logical: String,
        compiled: Option<String>,
        is_exception: bool,
    },
    /// A module: its name, suffixed where it is, and its name as written.
    Module { logical: String, written: String },
    /// A namespace, and whether it can clash ([`Rules::every_segment_clashes`]).
    Namespace {
        name: String,
        inner: Vec<Entity>,
        clashes: bool,
    },
}

impl Entity {
    /// The names folding a section in compares the entity by.
    fn folded_names(&self, rules: &Rules) -> Vec<String> {
        match self {
            Entity::Type {
                logical,
                compiled,
                is_exception,
            } => {
                let mut names = vec![logical.clone()];
                if *is_exception && rules.folding_reads_an_exception_as_compiled {
                    names = vec![format!("{logical}Exception")];
                }
                if rules.folding_reads_compiled_names {
                    names.extend(compiled.clone());
                }
                names
            }
            Entity::Module { logical, .. } => vec![logical.clone()],
            Entity::Namespace { name, .. } => vec![name.clone()],
        }
    }

    /// The names the entity takes at the root, which a global section's
    /// declaration must not be named.
    fn taken_names(&self, rules: &Rules) -> Vec<String> {
        match self {
            Entity::Type {
                logical, compiled, ..
            } => {
                let mut names = vec![logical.clone()];
                if rules.global_reads_compiled_names {
                    names.extend(compiled.clone());
                }
                names
            }
            Entity::Module { logical, .. } => vec![logical.clone()],
            Entity::Namespace { name, .. } if rules.global_sees_namespaces => vec![name.clone()],
            Entity::Namespace { .. } => Vec::new(),
        }
    }

    /// The name a module or namespace has as written, which a global
    /// section's module must not be named.
    fn written_name(&self, rules: &Rules) -> Option<&str> {
        match self {
            Entity::Module { written, .. } => Some(written),
            Entity::Namespace { name, .. } if rules.global_sees_namespaces => Some(name),
            _ => None,
        }
    }
}

/// The name `attributes` give what they mark, and whether one suffixes it,
/// by `rules`. The cells mark with `CompiledName` and `System.Obsolete`
/// passed a string, and `CompilationRepresentation` passed `ModuleSuffix` or
/// `None`, each by position or as [`Contents`] passes it by name.
fn read_attributes<V: Version>(
    attributes: &[Attribute<V>],
    rules: &Rules,
) -> (Option<String>, bool) {
    let string = |e: &Expr<V>| match e {
        Expr::Const(Const::String(s)) => s.clone(),
        _ => panic!("no cell passes {e:?} for a name"),
    };
    let mut compiled = None;
    let mut suffixed = false;
    for a in attributes {
        let name: Vec<&str> = a.name.segments().iter().map(|s| s.as_str()).collect();
        // The one argument, and the name it is passed by.
        let (by_name, arg) = match &a.args {
            AttributeArgs::Value(arg) => (None, arg),
            AttributeArgs::List(Args::Named { positional, named }) if positional.is_empty() => {
                let [(by_name, arg)] = named.as_slice() else {
                    panic!("no cell marks a declaration with {a:?}");
                };
                (Some(by_name.as_str()), arg)
            }
            AttributeArgs::List(_) => panic!("no cell marks a declaration with {a:?}"),
        };
        match (name.as_slice(), by_name) {
            (["CompiledName"], None) => compiled = Some(string(arg)),
            (["CompiledName"], Some("compiledName")) => {
                if rules.a_named_name_renames {
                    compiled = Some(string(arg));
                }
            }
            (["System", "Obsolete"], None) => {
                if rules.obsolete_renames {
                    compiled = Some(string(arg));
                }
            }
            (["CompilationRepresentation"], None) if *arg == module_suffix_flags() => {
                suffixed = true;
            }
            (["CompilationRepresentation"], Some("flags")) if *arg == module_suffix_flags() => {
                suffixed |= rules.named_flags_suffix;
            }
            (["CompilationRepresentation"], None) if *arg == no_flags() => {
                suffixed |= rules.any_flags_suffix;
            }
            _ => panic!("no cell marks a declaration with {a:?}"),
        }
    }
    (compiled, suffixed)
}

/// The names of the types `decls` define without type parameters.
fn plain_type_names<V: Version>(decls: &[ModuleDecl<V>]) -> HashSet<String> {
    let mut names = HashSet::new();
    for d in decls {
        if let ModuleDecl::Types(defs) = d {
            let plain = defs.as_slice().iter().filter(|t| t.typars().is_empty());
            names.extend(plain.map(|t| t.name().as_str().to_owned()));
        }
    }
    names
}

/// The entities `decls` give their namespace, where the types named
/// `suffixing` suffix a module of their name. No cell's section holds an
/// exception beside a module, where a recursive section reads the two
/// differently from another.
fn entities<V: Version>(
    decls: &[ModuleDecl<V>],
    suffixing: &HashSet<String>,
    rules: &Rules,
) -> Vec<Entity> {
    let mut out = Vec::new();
    for d in decls {
        match d {
            ModuleDecl::Types(defs) => {
                for t in defs.as_slice() {
                    let name = t.name().as_str();
                    let arity = t.typars().len();
                    let logical = if arity > 0 && rules.arity_in_a_type_name {
                        format!("{name}`{arity}")
                    } else {
                        name.to_owned()
                    };
                    let (compiled, suffixed) = read_attributes(t.attributes(), rules);
                    assert!(!suffixed, "no cell suffixes a type");
                    out.push(Entity::Type {
                        logical,
                        compiled,
                        is_exception: false,
                    });
                    if let (TypeRepr::Union(cases), true) = (t.repr(), rules.a_union_case_is_a_type)
                    {
                        out.extend(cases.as_slice().iter().map(|c| Entity::Type {
                            logical: c.name().as_str().to_owned(),
                            compiled: None,
                            is_exception: false,
                        }));
                    }
                }
            }
            ModuleDecl::Exception(e) => out.push(Entity::Type {
                logical: e.name().as_str().to_owned(),
                compiled: None,
                is_exception: true,
            }),
            ModuleDecl::NestedModule(m) => {
                let written = m.name.as_str().to_owned();
                let (compiled, suffixed) = read_attributes(&m.attributes, rules);
                assert!(compiled.is_none(), "no cell renames a module");
                let suffixed =
                    (suffixed && rules.an_attribute_suffixes) || suffixing.contains(&written);
                let logical = if suffixed {
                    format!("{written}Module")
                } else {
                    written.clone()
                };
                out.push(Entity::Module { logical, written });
            }
            ModuleDecl::ModuleAbbrev { name, .. } => {
                if rules.a_module_abbreviation_is_a_module {
                    let name = name.as_str().to_owned();
                    out.push(Entity::Module {
                        logical: name.clone(),
                        written: name,
                    });
                }
            }
            ModuleDecl::Expr(Expr::Const(Const::Unit)) => {}
            ModuleDecl::Let(_) | ModuleDecl::Expr(_) | ModuleDecl::Open(_) => {
                panic!("no cell declares {d:?}")
            }
        }
    }
    out
}

/// Folds `new` into `acc`, the entities of one namespace, adding the code
/// of each clash to `clashes`.
fn fold(
    acc: &mut Vec<Entity>,
    new: Vec<Entity>,
    lang: LanguageVersion,
    rules: &Rules,
    clashes: &mut Vec<i64>,
) {
    for e2 in new {
        let names = e2.folded_names(rules);
        let shares = |e1: &Entity| e1.folded_names(rules).iter().any(|n| names.contains(n));
        let Some(e1) = acc.iter_mut().find(|e1| shares(e1)) else {
            acc.push(e2);
            continue;
        };
        let namespace_and_type = if lang >= LanguageVersion::V8_0 {
            rules.codes.namespace_and_type.0
        } else {
            rules.codes.namespace_and_type.1
        };
        match (e1, e2) {
            (Entity::Namespace { inner: a, .. }, Entity::Namespace { inner: b, .. }) => {
                fold(a, b, lang, rules, clashes);
            }
            (Entity::Namespace { clashes: false, .. }, _)
            | (_, Entity::Namespace { clashes: false, .. }) => {}
            (Entity::Namespace { .. }, Entity::Module { .. })
            | (Entity::Module { .. }, Entity::Namespace { .. }) => {
                clashes.push(rules.codes.namespace_and_module);
            }
            (Entity::Namespace { .. }, Entity::Type { .. })
            | (Entity::Type { .. }, Entity::Namespace { .. }) => clashes.push(namespace_and_type),
            (Entity::Type { .. }, Entity::Type { .. }) => clashes.push(rules.codes.two_types),
            (Entity::Module { .. }, Entity::Module { .. }) => {
                clashes.push(rules.codes.two_modules);
            }
            (Entity::Module { .. }, Entity::Type { .. })
            | (Entity::Type { .. }, Entity::Module { .. }) => {
                clashes.push(rules.codes.module_and_type);
            }
        }
    }
}

/// Declares `e`, of a global section, at the `root`, adding FCS's code to
/// `clashes` if a name it must find free there is taken.
fn declare_at_the_root(root: &mut Vec<Entity>, e: Entity, rules: &Rules, clashes: &mut Vec<i64>) {
    let taken = |name: &str| {
        root.iter()
            .any(|r| r.taken_names(rules).iter().any(|n| n == name))
    };
    let clash = match &e {
        Entity::Type {
            logical,
            is_exception,
            ..
        } => {
            taken(logical)
                || *is_exception
                    && rules.global_checks_an_exception_as_compiled
                    && taken(&format!("{logical}Exception"))
        }
        Entity::Module { logical, written } => {
            taken(logical)
                || rules.global_reads_unsuffixed_names
                    && root
                        .iter()
                        .any(|r| r.written_name(rules) == Some(written.as_str()))
        }
        Entity::Namespace { .. } => unreachable!("a section's declarations name no namespace"),
    };
    if clash {
        clashes.push(rules.codes.in_the_global_namespace);
    }
    root.push(e);
}

/// The codes of the clashes FCS's checker finds at `lang` in a file of
/// `sections`, by `rules`, in the order it folds the sections in. After a
/// clash the entities kept are not FCS's, which keeps the earlier of two,
/// so only whether there is a clash, and in a file of two sections which,
/// is its reading.
fn reference<V: Version>(
    sections: &[Namespace<V>],
    lang: LanguageVersion,
    rules: &Rules,
) -> Vec<i64> {
    let every_plain_type: HashSet<String> = sections
        .iter()
        .flat_map(|s| plain_type_names(s.body().decls()))
        .collect();
    let mut root = Vec::new();
    let mut clashes = Vec::new();
    for s in sections {
        let decls = s.body().decls();
        let suffixing = match rules.suffixing {
            Suffixing::OwnSection => plain_type_names(decls),
            Suffixing::WholeFile => every_plain_type.clone(),
            Suffixing::Never => HashSet::new(),
        };
        let own = entities(decls, &suffixing, rules);
        match s.name() {
            NamespaceName::Global => {
                for e in own {
                    declare_at_the_root(&mut root, e, rules, &mut clashes);
                }
            }
            NamespaceName::Named(_)
                if own.is_empty() && !rules.an_empty_section_declares_its_namespaces => {}
            NamespaceName::Named(path) => {
                let segments: Vec<&str> = path.segments().iter().map(|s| s.as_str()).collect();
                let wrapped = if rules.a_path_nests {
                    let last = segments.len() - 1;
                    let nest = |inner: Vec<Entity>, (i, name): (usize, &&str)| {
                        vec![Entity::Namespace {
                            name: (*name).to_owned(),
                            inner,
                            clashes: i == last || rules.every_segment_clashes,
                        }]
                    };
                    segments.iter().enumerate().rev().fold(own, nest)
                } else {
                    vec![Entity::Namespace {
                        name: segments.join("."),
                        inner: own,
                        clashes: true,
                    }]
                };
                fold(&mut root, wrapped, lang, rules, &mut clashes);
            }
        }
    }
    clashes
}

/// `codes`, each once, in order.
fn set(codes: &[i64]) -> Vec<i64> {
    let set: BTreeSet<i64> = codes.iter().copied().collect();
    set.into_iter().collect()
}

/// How many cells share a file.
const CHUNK: usize = 64;

/// The versions at which a cell of two sections that the reference refuses
/// is checked alone as well as in a file of others: the default, and one
/// that the compiler before 8.0's grades.
const ALONE: [LanguageVersion; 2] = [LanguageVersion::V7_0, LanguageVersion::DEFAULT];

/// The codes of the errors FCS's checker reports at `lang` on the lines of
/// each of `texts`, checked as one file in that order.
fn fcs_codes(texts: &[&str], lang: LanguageVersion) -> Vec<Vec<i64>> {
    let mut source = String::new();
    let mut starts = Vec::new();
    for text in texts {
        assert!(text.ends_with('\n'), "a printed section ends its line");
        starts.push(source.lines().count() + 1);
        source.push_str(text);
    }
    let mut codes = vec![Vec::new(); texts.len()];
    for (line, code, _) in check_standalone_errors(&source, lang) {
        let i = starts
            .iter()
            .rposition(|&start| start as u64 <= line)
            .unwrap_or_else(|| panic!("FCS reports FS{code:04} on line {line} of\n{source}"));
        codes[i].push(code);
    }
    codes.iter().map(|c| set(c)).collect()
}

/// The files that grade the cells at `lang`, each a list of cells, given
/// what the reference `expects` of each cell.
///
/// FCS reports a clash below a root namespace at the end of the file, and
/// not at all if it has reported another error by then. So the cells the
/// reference accepts share files, which must then draw no error, and one
/// FCS refused there could not be hidden by another's error. A cell of two
/// sections that the reference refuses shares a file with others of its
/// two names, whose clashes are all at the root or all below it; at each of
/// [`ALONE`] it has a file of its own as well. A cell of three sections
/// that the reference refuses has a file of its own.
fn files(cells: &[Cell], expects: &[Vec<i64>], lang: LanguageVersion) -> Vec<Vec<usize>> {
    let accepted: Vec<usize> = (0..cells.len())
        .filter(|&i| expects[i].is_empty())
        .collect();
    let mut out: Vec<Vec<usize>> = accepted.chunks(CHUNK).map(<[usize]>::to_vec).collect();
    let mut by_names: BTreeMap<(Name, Name), Vec<usize>> = BTreeMap::new();
    for (i, cell) in cells.iter().enumerate() {
        match (expects[i].is_empty(), cell.sections.as_slice()) {
            (true, _) => {}
            (false, [a, b]) => {
                by_names.entry((a.name, b.name)).or_default().push(i);
                if ALONE.contains(&lang) {
                    out.push(vec![i]);
                }
            }
            (false, _) => out.push(vec![i]),
        }
    }
    for group in by_names.values() {
        out.extend(group.chunks(CHUNK).map(<[usize]>::to_vec));
    }
    out
}

/// A cell's container, and the codes FCS reports for it, each once.
type Class = (&'static str, Vec<i64>);

/// What grading the cells at one version found.
struct Graded {
    /// Each cell where FCS's reading is not the reference's.
    failures: Vec<String>,
    /// How many cells of each class FCS graded.
    census: BTreeMap<Class, usize>,
    /// How many of them, of each class FCS refuses, the tree builds.
    built_though_refused: BTreeMap<Class, usize>,
}

/// Grades every cell at `V`: FCS's codes for each, in each file it is
/// checked in ([`files`]), against the reference's.
fn grade<V: Version>() -> Graded {
    let lang = V::LANGUAGE;
    let rules = fcs_rules();
    let cells = cells();
    let mut texts = Vec::new();
    let mut expects = Vec::new();
    let mut builds = Vec::new();
    for cell in &cells {
        let sections = cell.build::<V>();
        let printed = text(&sections);
        expects.push(set(&reference(&sections, lang, &rules)));
        // What FCS grades is what the printer writes for the file.
        let file = tree_file(sections);
        if let Some(file) = &file {
            assert_eq!(print_impl_file(file), printed, "{cell:?}");
        }
        builds.push(file.is_some());
        texts.push(printed);
    }
    let files = files(&cells, &expects, lang);
    let read = par_map(files.len(), |n| {
        let file: Vec<&str> = files[n].iter().map(|&i| texts[i].as_str()).collect();
        fcs_codes(&file, lang)
    });
    let mut failures = Vec::new();
    let mut readings: Vec<Vec<Vec<i64>>> = vec![Vec::new(); cells.len()];
    for (file, codes) in files.iter().zip(read) {
        for (&i, codes) in file.iter().zip(codes) {
            readings[i].push(codes);
        }
    }
    let mut census: BTreeMap<Class, usize> = BTreeMap::new();
    let mut built_though_refused: BTreeMap<Class, usize> = BTreeMap::new();
    for (i, cell) in cells.iter().enumerate() {
        let expected = &expects[i];
        assert!(!readings[i].is_empty(), "no file grades {cell:?}");
        // A cell of three sections draws some of the reference's codes: FCS
        // reports no clash below a root namespace after another error.
        let agrees = |fcs: &Vec<i64>| {
            if cell.sections.len() > 2 && !expected.is_empty() {
                !fcs.is_empty() && fcs.iter().all(|c| expected.contains(c))
            } else {
                fcs == expected
            }
        };
        if !readings[i].iter().all(agrees) {
            failures.push(format!(
                "{} at {lang:?}: the reference expects {expected:?}, FCS reports {:?}\n{}",
                cell.container, readings[i], texts[i]
            ));
        }
        let class = (cell.container, readings[i][0].clone());
        *census.entry(class.clone()).or_default() += 1;
        if !class.1.is_empty() && builds[i] {
            *built_though_refused.entry(class).or_default() += 1;
        }
    }
    Graded {
        failures,
        census,
        built_though_refused,
    }
}

/// How many cells of each class there are from F# 8.0: a container, and the
/// codes FCS reports for the cell, none for one it accepts.
const CENSUS: &[(&str, &[i64], usize)] = &[
    (ONE_SECTION, &[], 456),
    (ONE_NAMESPACE, &[], 2360),
    (ONE_NAMESPACE, &[248], 152),
    (ONE_NAMESPACE, &[248, 249], 8),
    (ONE_NAMESPACE, &[249], 208),
    (ONE_NAMESPACE, &[250], 160),
    (TWO_GLOBAL, &[], 1088),
    (TWO_GLOBAL, &[37], 356),
    (NAMED_AS_ENTITY, &[], 1368),
    (NAMED_AS_ENTITY, &[247], 192),
    (NAMED_AS_ENTITY, &[3889], 264),
    (BESIDE_GLOBAL, &[], 1308),
    (BESIDE_GLOBAL, &[37], 288),
    (BESIDE_GLOBAL, &[247], 96),
    (BESIDE_GLOBAL, &[3889], 132),
    (UNRELATED, &[], 4560),
    (THREE_SECTIONS, &[], 59),
    (THREE_SECTIONS, &[37], 28),
    (THREE_SECTIONS, &[37, 3889], 2),
    (THREE_SECTIONS, &[247], 25),
    (THREE_SECTIONS, &[248], 12),
    (THREE_SECTIONS, &[249], 28),
    (THREE_SECTIONS, &[250], 24),
    (THREE_SECTIONS, &[3889], 38),
];

/// How many cells of each class FCS refuses the tree builds, from F# 8.0:
/// every one of [`CENSUS`]'s, 2,013 cells (#1432).
const BUILT_THOUGH_REFUSED: &[(&str, &[i64], usize)] = &[
    (ONE_NAMESPACE, &[248], 152),
    (ONE_NAMESPACE, &[248, 249], 8),
    (ONE_NAMESPACE, &[249], 208),
    (ONE_NAMESPACE, &[250], 160),
    (TWO_GLOBAL, &[37], 356),
    (NAMED_AS_ENTITY, &[247], 192),
    (NAMED_AS_ENTITY, &[3889], 264),
    (BESIDE_GLOBAL, &[37], 288),
    (BESIDE_GLOBAL, &[247], 96),
    (BESIDE_GLOBAL, &[3889], 132),
    (THREE_SECTIONS, &[37], 28),
    (THREE_SECTIONS, &[37, 3889], 2),
    (THREE_SECTIONS, &[247], 25),
    (THREE_SECTIONS, &[248], 12),
    (THREE_SECTIONS, &[249], 28),
    (THREE_SECTIONS, &[250], 24),
    (THREE_SECTIONS, &[3889], 38),
];

/// `pinned` as FCS grades the cells at `lang`: below 8.0 it reports FS0247
/// where it reports FS3889 from 8.0.
fn pinned_at(
    pinned: &[(&'static str, &[i64], usize)],
    lang: LanguageVersion,
) -> BTreeMap<Class, usize> {
    let mut out: BTreeMap<Class, usize> = BTreeMap::new();
    for &(container, codes, count) in pinned {
        let code = |&c: &i64| {
            if c == 3889 && lang < LanguageVersion::V8_0 {
                247
            } else {
                c
            }
        };
        let codes: Vec<i64> = codes.iter().map(code).collect();
        *out.entry((container, set(&codes))).or_default() += count;
    }
    out
}

/// FCS reads every cell as the reference does at `V`, the cells are of the
/// classes pinned, FCS accepts some cell of every container and refuses
/// some of every one but the controls ([`MUST_ACCEPT`]), and the tree builds
/// as many of those FCS refuses as pinned.
fn the_reference_reads_as_fcs<V: Version>() {
    let lang = V::LANGUAGE;
    let graded = grade::<V>();
    eprintln!(
        "{lang:?}: (container, FCS's codes) -> cells: {:#?}",
        graded.census
    );
    assert!(
        graded.failures.is_empty(),
        "{} cells\n{}",
        graded.failures.len(),
        graded.failures.join("\n\n")
    );
    assert_eq!(
        graded.census,
        pinned_at(CENSUS, lang),
        "the census at {lang:?}"
    );
    for container in CONTAINERS {
        let accepted = graded.census.get(&(container, Vec::new()));
        assert!(
            accepted.is_some(),
            "FCS accepts no cell of {container} at {lang:?}"
        );
        let of_container = |(c, codes): &&Class| *c == container && !codes.is_empty();
        let refuses = graded.census.keys().any(|class| of_container(&class));
        assert_eq!(
            refuses,
            !MUST_ACCEPT.contains(&container),
            "the cells FCS refuses of {container} at {lang:?}"
        );
    }
    assert_eq!(
        graded.built_though_refused,
        pinned_at(BUILT_THOUGH_REFUSED, lang),
        "the cells FCS refuses that the tree builds, at {lang:?}"
    );
}

macro_rules! per_version {
    ($($module:ident: $version:ty;)*) => {$(
        mod $module {
            use super::*;

            #[test]
            fn the_reference_reads_as_fcs() {
                super::the_reference_reads_as_fcs::<$version>();
            }
        }
    )*};
}

per_version! {
    v4_6: V4_6;
    v4_7: V4_7;
    v5_0: V5_0;
    v6_0: V6_0;
    v7_0: V7_0;
    v8_0: V8_0;
    v9_0: V9_0;
    v10_0: V10_0;
    v11_0: V11_0;
    preview: Preview;
}

/// The versions on either side of each of the reference's rules that names
/// one.
const EITHER_SIDE: [LanguageVersion; 2] = [LanguageVersion::V7_0, LanguageVersion::V8_0];

/// Each rule of the reference decides some cell of up to two sections:
/// changed, it reads one differently, which FCS, reading as the reference
/// does, then refutes.
#[test]
fn every_rule_decides_a_cell() {
    let fcs = fcs_rules();
    let cells: Vec<Vec<Namespace<DefaultVersion>>> = cells()
        .iter()
        .filter(|c| c.sections.len() <= 2)
        .map(Cell::build)
        .collect();
    let ablations = ablations();
    let misread = par_map(ablations.len(), |n| {
        let (_, rules) = &ablations[n];
        let differs = |sections: &&Vec<Namespace<DefaultVersion>>| {
            EITHER_SIDE.iter().any(|&lang| {
                set(&reference(sections, lang, rules)) != set(&reference(sections, lang, &fcs))
            })
        };
        cells.iter().filter(differs).count()
    });
    let report: Vec<(&str, usize)> = ablations
        .iter()
        .map(|(name, _)| *name)
        .zip(misread)
        .collect();
    eprintln!("rule changed -> cells read differently: {report:#?}");
    for (name, misread) in report {
        assert!(misread > 0, "no cell tells FCS's rule from: {name}");
    }
}

/// The contents hold one of every kind of the in-list table that a
/// namespace takes, built as the table builds it; the rest of the table's
/// kinds are values, which no namespace takes.
#[test]
fn the_contents_hold_every_kind_a_namespace_takes() {
    for i in [0, 1] {
        let n = Names::of_the_list_table(i);
        let mut found = 0;
        for (kind, decl) in kinds::<DefaultVersion>(i) {
            let contents: Vec<Contents> = Contents::ALL
                .into_iter()
                .filter(|c| c.kind() == Some(kind))
                .collect();
            if decl.is_namespace_value() {
                assert!(contents.is_empty(), "{kind} is a value");
                continue;
            }
            let [contents] = contents.as_slice() else {
                panic!("{kind} is the kind of {contents:?}");
            };
            assert_eq!(contents.declares(&n), vec![decl], "{kind}");
            found += 1;
        }
        let of_a_kind = Contents::ALL.iter().filter(|c| c.kind().is_some()).count();
        assert_eq!(found, of_a_kind, "a contents names a kind the table lacks");
    }
}

/// Every name and every contents is in some cell of two sections, and the
/// cells' names are their own: no two cells print a line alike but
/// `namespace global`.
#[test]
fn the_cells_cover_their_alphabets_over_names_of_their_own() {
    let cells = cells();
    let pairs = || cells.iter().filter(|c| c.sections.len() == 2);
    for name in Name::ALL {
        assert!(
            pairs().any(|c| c.sections.iter().any(|s| s.name == name)),
            "{name:?}"
        );
    }
    for contents in Contents::ALL {
        let holds = |c: &&Cell| c.sections.iter().any(|s| s.contents == contents);
        assert!(pairs().any(|c| holds(&c)), "{contents:?}");
    }
    let mut owner: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for cell in &cells {
        let printed = text(&cell.build::<DefaultVersion>());
        for word in printed.split(|c: char| !c.is_alphanumeric() && c != '_') {
            // A name of the cell's own: a literal starts with its digits.
            let named = word.starts_with(|c: char| c.is_alphabetic())
                && word.chars().any(|c| c.is_ascii_digit());
            if !named {
                continue;
            }
            let first = *owner.entry(word.to_owned()).or_insert(cell.index);
            assert_eq!(
                first, cell.index,
                "cells {first} and {} share {word}",
                cell.index
            );
        }
    }
}

/// FCS reports a clash below a root namespace when it has checked the
/// whole file, and only if it has reported no error by then: beside a clash
/// at the root, before it or after, the one below `P` draws nothing. So a
/// file's codes are not the union of its sections' clashes, and no cell
/// FCS refuses shares a file with one whose clash could hide its own
/// ([`files`]).
#[test]
fn a_clash_below_a_root_namespace_hides_behind_another_error() {
    let below = "namespace P\ntype Z = | A\nnamespace P\ntype Z = | B\n";
    let at_the_root = "namespace global\ntype X = | A\nnamespace global\ntype X = | B\n";
    for lang in ALONE {
        let codes = |source: &str| fcs_codes(&[source], lang).remove(0);
        assert_eq!(codes(below), [249], "{lang:?}");
        assert_eq!(codes(at_the_root), [37], "{lang:?}");
        assert_eq!(codes(&format!("{below}{at_the_root}")), [37], "{lang:?}");
        assert_eq!(codes(&format!("{at_the_root}{below}")), [37], "{lang:?}");
    }
}

fn section() -> impl Strategy<Value = Section> {
    (
        prop::sample::select(Name::ALL.to_vec()),
        any::<bool>(),
        prop::sample::select(Contents::ALL.to_vec()),
    )
        .prop_map(|(name, is_rec, contents)| Section {
            name,
            is_rec,
            contents,
        })
}

proptest! {
    // A failure persisted would be replayed against the next change to the
    // reference, whatever it was.
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::with_cases(4096)
    })]

    /// By the reference a file clashes exactly where two of its sections,
    /// in their order, do: no three sections clash where no two of them do,
    /// nor do any two stop clashing beside others.
    #[test]
    fn a_file_clashes_where_two_of_its_sections_do(
        sections in prop::collection::vec(section(), 2..=5),
        before_8 in any::<bool>(),
    ) {
        let lang = if before_8 { LanguageVersion::V7_0 } else { LanguageVersion::DEFAULT };
        let rules = fcs_rules();
        let built: Vec<Namespace<DefaultVersion>> = sections
            .iter()
            .enumerate()
            .map(|(slot, s)| s.build(0, slot))
            .collect();
        let whole = !reference(&built, lang, &rules).is_empty();
        let mut some_pair = false;
        for j in 0..built.len() {
            for i in 0..j {
                let pair = [built[i].clone(), built[j].clone()];
                some_pair |= !reference(&pair, lang, &rules).is_empty();
            }
        }
        prop_assert_eq!(whole, some_pair, "{:?}", sections);
    }
}
