//! The cells behind `opened_module_head_grid` (#1996). Each cell puts a
//! referenced assembly's module `H` against a type `H` that the probe file
//! declares, and reads `H.Leaf` or `H.Leaf.Length`.
//!
//! In an expression, F# looks for modules of the head's name before types
//! (`ResolveExprLongIdentPrim`: `moduleSearch`, then `tyconSearch`). So where
//! the module declares `Leaf`, F# uses the module, wherever the type is
//! written. The cells vary:
//!
//! - the **kind** of the file's type ([`Kind`]): a class or a record with a
//!   static `Leaf`, a union with a case `Leaf` (unions and records with and
//!   without `[<RequireQualifiedAccess>]`), an abbreviation of a referenced
//!   class with a static `Leaf`, or a module alias of a module of the probe
//!   that declares `let Leaf`;
//! - where the type is written ([`Placement`]): before or after the probe's
//!   `open`;
//! - how the module comes into scope ([`Route`]): a namespace that the probe
//!   opens, an `[<AutoOpen>]` module of it, an `[<AutoOpen>]` module inside
//!   one of those, an `[<AutoOpen>]` module of a module that the probe opens,
//!   the probe's enclosing namespace, that namespace's parent, a namespace or
//!   a module that an `[<assembly: AutoOpen>]` names, an `[<AutoOpen>]`
//!   module of such a module, or not at all;
//! - which of the two declares `Leaf` ([`Holds`]): both, the module, or the
//!   type (if neither did, the probe wouldn't compile);
//! - **what** the module declares as `Leaf` ([`Content`]): a value, a
//!   function, a literal, a struct, a class, a record, a union with a case
//!   `Leaf`, an exception, an active pattern, a nested module, an
//!   abbreviation, a measure, a delegate, an enum, a private value, or an
//!   extension member. Apart from the value, each is tried with a class and a
//!   union, both placements, and both holdings where the module declares
//!   `Leaf`, on the opened namespace's route only (what the module declares
//!   doesn't depend on how it came into scope). FCS may report an error for
//!   some of them, and the cell then pins that;
//! - the **accessibility** ([`Access`]) of the module and of the
//!   `[<AutoOpen>]` module that holds it: public, internal, or internal with
//!   the probe a friend of the fixture (`InternalsVisibleTo`). Each is tried
//!   with a class and a union, both placements, and both holdings where the
//!   module declares `Leaf`, on the opened namespace's route and its
//!   `[<AutoOpen>]` module's;
//! - the **position** ([`Position`]): an expression, or a pattern (where F#
//!   looks for the type first). Patterns are tried with every kind, both
//!   placements, and everything the module can declare (including a literal
//!   and an active pattern, which can appear in a pattern), on the opened
//!   namespace's route;
//! - the **tail** ([`Tail`]): `H.Leaf`, or `H.Leaf.Length`, where every
//!   `Leaf` is a string (a union case has no `Length`, so unions are probed
//!   without it).
//!
//! Every cell has a head of its own, `H<key>`, so one fixture assembly holds
//! them all, and a few probe files ([`probes`]) read them.

use std::fmt::Write as _;

/// The fixture's `<AssemblyName>`.
pub const ASM: &str = "SemaModuleHeadFixture";
/// The namespace the probe opens.
pub const OPENED: &str = "ModHead.Opened";
/// The probe's enclosing namespace, which the fixture also declares.
pub const ENCLOSING: &str = "ModHead.Enclosing";
/// The fixture's namespace-shaped `[<assembly: AutoOpen>]` target.
pub const IMPLICIT: &str = "ModHead.Implicit";
/// The fixture's module-shaped `[<assembly: AutoOpen>]` target.
pub const MANIFEST_MODULE: &str = "ModHead.ManifestHost.Host";
/// The parent of [`ENCLOSING`].
pub const PARENT: &str = "ModHead";
/// The module the probe opens, whose `[<AutoOpen>]` modules hold
/// [`Route::OpenedModuleAutoOpen`]'s modules.
pub const OPENED_MODULE: &str = "ModHead.Hosts.HostMod";
/// The namespace of the classes the abbreviations name.
pub const TARGETS: &str = "ModHead.Targets";
/// The name of the probe file that opens [`OPENED`].
pub const PROBE_FILE: &str = "ModuleHeadProbe.fs";
/// The name of the probe file of the cells whose module or host is
/// [`Access::Friend`]: it opens [`OPENED`], and its assembly, which `fcs-dump`
/// names after its first file, is [`FRIEND_ASM`].
pub const PROBE_FRIEND_FILE: &str = "ModuleHeadFriendProbe.fs";
/// The name of the probe file of the [`Position::Pattern`] cells, which opens
/// [`OPENED`].
pub const PROBE_PATTERN_FILE: &str = "ModuleHeadPatternProbe.fs";
/// The assembly the fixture grants `InternalsVisibleTo`.
pub const FRIEND_ASM: &str = "ModuleHeadFriendProbe";
/// The name of the probe file that opens [`OPENED_MODULE`].
pub const PROBE_MODULE_FILE: &str = "ModuleHeadModuleProbe.fs";
/// The module alias `opened_module_head_grid`'s alias test writes,
/// and the name of a module of [`OPENED`] holding a value `Leaf`.
pub const ALIAS_HEAD: &str = "HAliased";
/// The name every path reads after its head.
pub const LEAF: &str = "Leaf";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Class,
    Record {
        rqa: bool,
    },
    Union {
        rqa: bool,
    },
    Abbreviation,
    /// A module alias `module H = Real<H>` of a module of the probe holding
    /// `let Leaf`: the alias fixes what the head names.
    Alias,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Class,
        Kind::Record { rqa: false },
        Kind::Record { rqa: true },
        Kind::Union { rqa: false },
        Kind::Union { rqa: true },
        Kind::Abbreviation,
        Kind::Alias,
    ];

    fn tag(self) -> &'static str {
        match self {
            Kind::Class => "c",
            Kind::Record { rqa: false } => "r",
            Kind::Record { rqa: true } => "rq",
            Kind::Union { rqa: false } => "u",
            Kind::Union { rqa: true } => "uq",
            Kind::Abbreviation => "a",
            Kind::Alias => "al",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Placement {
    BeforeOpen,
    AfterOpen,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Route {
    /// `module H` in [`OPENED`].
    Opened,
    /// `module H` in an `[<AutoOpen>]` module of [`OPENED`].
    OpenedAutoOpen,
    /// `module H` in an `[<AutoOpen>]` module of the module
    /// [`OPENED_MODULE`], which the probe opens.
    OpenedModuleAutoOpen,
    /// `module H` in [`ENCLOSING`].
    Enclosing,
    /// `module H` in [`IMPLICIT`].
    AssemblyAutoOpen,
    /// `module H` in [`MANIFEST_MODULE`].
    AssemblyAutoOpenModule,
    /// `module H` in an `[<AutoOpen>]` module of [`MANIFEST_MODULE`].
    AssemblyAutoOpenModuleAutoOpen,
    /// `module H` in an `[<AutoOpen>]` module of an `[<AutoOpen>]` module of
    /// [`OPENED`].
    NestedAutoOpen,
    /// `module H` in [`PARENT`].
    Parent,
    /// No module `H` anywhere: the type alone holds the head.
    Absent,
}

impl Route {
    pub const ALL: [Route; 10] = [
        Route::Opened,
        Route::OpenedAutoOpen,
        Route::OpenedModuleAutoOpen,
        Route::Enclosing,
        Route::AssemblyAutoOpen,
        Route::AssemblyAutoOpenModule,
        Route::AssemblyAutoOpenModuleAutoOpen,
        Route::NestedAutoOpen,
        Route::Parent,
        Route::Absent,
    ];

    fn tag(self) -> &'static str {
        match self {
            Route::Opened => "O",
            Route::OpenedAutoOpen => "A",
            Route::OpenedModuleAutoOpen => "D",
            Route::Enclosing => "E",
            Route::AssemblyAutoOpen => "I",
            Route::AssemblyAutoOpenModule => "M",
            Route::AssemblyAutoOpenModuleAutoOpen => "Q",
            Route::NestedAutoOpen => "N",
            Route::Parent => "P",
            Route::Absent => "X",
        }
    }

    /// The namespace the cell's module is declared in, and the modules
    /// around it, outermost first, by compiled name.
    pub fn home(self, head: &str) -> (&'static str, Vec<String>) {
        let host = OPENED_MODULE.rsplit_once('.').expect("dotted").1;
        let manifest = MANIFEST_MODULE.rsplit_once('.').expect("dotted");
        match self {
            Route::Opened => (OPENED, vec![]),
            Route::OpenedAutoOpen => (OPENED, vec![format!("Auto{head}")]),
            Route::NestedAutoOpen => (OPENED, vec![format!("Outer{head}"), format!("Inner{head}")]),
            Route::OpenedModuleAutoOpen => (
                OPENED_MODULE.rsplit_once('.').expect("dotted").0,
                vec![host.to_string(), format!("Auto{head}")],
            ),
            Route::Enclosing => (ENCLOSING, vec![]),
            Route::AssemblyAutoOpen => (IMPLICIT, vec![]),
            Route::AssemblyAutoOpenModule => {
                let ns: &'static str = MANIFEST_MODULE.rsplit_once('.').expect("dotted").0;
                (ns, vec![manifest.1.to_string()])
            }
            Route::AssemblyAutoOpenModuleAutoOpen => {
                let ns: &'static str = MANIFEST_MODULE.rsplit_once('.').expect("dotted").0;
                (ns, vec![manifest.1.to_string(), format!("Auto{head}")])
            }
            Route::Parent | Route::Absent => (PARENT, vec![]),
        }
    }
}

/// The accessibility of a module, or of the `[<AutoOpen>]` module holding it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    Public,
    /// `internal`, the probe not a friend of the fixture.
    Internal,
    /// `internal`, the probe a friend: its file is [`PROBE_FRIEND_FILE`],
    /// whose assembly the fixture names in `InternalsVisibleTo`.
    Friend,
}

impl Access {
    fn tag(self) -> &'static str {
        match self {
            Access::Public => "",
            Access::Internal => "In",
            Access::Friend => "Fr",
        }
    }

    fn keyword(self) -> &'static str {
        match self {
            Access::Public => "",
            Access::Internal | Access::Friend => "internal ",
        }
    }
}

/// What the module holds by the name `Leaf`, where it holds it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Content {
    Value,
    Function,
    Literal,
    Struct,
    Class,
    Record,
    UnionCase,
    Exception,
    ActivePattern,
    NestedModule,
    Abbreviation,
    Measure,
    Delegate,
    Enum,
    PrivateValue,
    Extension,
}

impl Content {
    pub const ALL: [Content; 16] = [
        Content::Value,
        Content::Function,
        Content::Literal,
        Content::Struct,
        Content::Class,
        Content::Record,
        Content::UnionCase,
        Content::Exception,
        Content::ActivePattern,
        Content::NestedModule,
        Content::Abbreviation,
        Content::Measure,
        Content::Delegate,
        Content::Enum,
        Content::PrivateValue,
        Content::Extension,
    ];

    /// The tag in a cell's head; the value, the base of every route, has none.
    fn tag(self) -> &'static str {
        match self {
            Content::Value => "",
            Content::Function => "F",
            Content::Literal => "Li",
            Content::Struct => "S",
            Content::Class => "C",
            Content::Record => "R",
            Content::UnionCase => "U",
            Content::Exception => "X",
            Content::ActivePattern => "Ap",
            Content::NestedModule => "Nm",
            Content::Abbreviation => "Ab",
            Content::Measure => "Me",
            Content::Delegate => "De",
            Content::Enum => "En",
            Content::PrivateValue => "Pv",
            Content::Extension => "Ex",
        }
    }

    /// The declaration of `name` in the module of the cell headed `head`, at
    /// `indent`. The union is called `U`; the abbreviation names
    /// [`TARGETS`]'s `Abbr<head>`; the extension extends [`TARGETS`]'s
    /// `Extended`.
    fn declare(self, name: &str, head: &str, indent: &str) -> String {
        let body = match self {
            Content::Value => format!("let {name} = \"m\""),
            Content::Function => format!("let {name} () = \"m\""),
            Content::Literal => format!("[<Literal>]\nlet {name} = \"m\""),
            Content::Struct => format!("[<Struct>]\ntype {name} = struct end"),
            Content::Class => format!("type {name}() =\n    member _.X = 1"),
            Content::Record => format!("type {name} = {{ A : int }}"),
            Content::UnionCase => format!("type U =\n    | {name}\n    | Spare"),
            Content::Exception => format!("exception {name} of string"),
            Content::ActivePattern => format!("let (|{name}|_|) (x : int) = Some x"),
            Content::NestedModule => format!("module {name} =\n    let x = 1"),
            Content::Abbreviation => format!("type {name} = {TARGETS}.Abbr{head}"),
            Content::Measure => format!("[<Measure>]\ntype {name}"),
            Content::Delegate => format!("type {name} = delegate of int -> int"),
            Content::Enum => format!("type {name} =\n    | A = 0\n    | B = 1"),
            Content::PrivateValue => format!("let private {name} = \"m\""),
            Content::Extension => {
                format!("type {TARGETS}.Extended with\n    static member {name} = \"m\"")
            }
        };
        let mut out = String::new();
        for line in body.lines() {
            let _ = writeln!(out, "{indent}{line}");
        }
        out
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Holds {
    Both,
    Module,
    Type,
}

impl Holds {
    pub const ALL: [Holds; 3] = [Holds::Both, Holds::Module, Holds::Type];

    pub fn module(self) -> bool {
        matches!(self, Holds::Both | Holds::Module)
    }

    pub fn type_(self) -> bool {
        matches!(self, Holds::Both | Holds::Type)
    }

    fn tag(self) -> &'static str {
        match self {
            Holds::Both => "b",
            Holds::Module => "m",
            Holds::Type => "t",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tail {
    /// `H.Leaf`.
    Leaf,
    /// `H.Leaf.Length`.
    Length,
}

/// One cell.
#[derive(Clone, Copy, Debug)]
pub struct Cell {
    pub kind: Kind,
    pub placement: Placement,
    pub route: Route,
    pub holds: Holds,
    pub content: Content,
    pub tail: Tail,
    /// The module's accessibility.
    pub module_access: Access,
    /// The accessibility of the `[<AutoOpen>]` module holding it, on
    /// [`Route::OpenedAutoOpen`].
    pub host_access: Access,
    /// Where the path is written.
    pub position: Position,
}

/// Where a cell's path is written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Position {
    /// `let e = H.Leaf`.
    Expression,
    /// `match x with H.Leaf -> …`: F# searches the type before any module
    /// there (`ResolvePatternLongIdentPrim`), the reverse of an expression.
    Pattern,
}

impl Cell {
    /// The cell's own head, `H` and its dimensions' tags.
    pub fn head(&self) -> String {
        format!(
            "H{}{}{}{}{}{}{}{}{}",
            self.route.tag(),
            self.kind.tag(),
            match self.placement {
                Placement::BeforeOpen => "B",
                Placement::AfterOpen => "A",
            },
            self.holds.tag(),
            self.content.tag(),
            self.module_access.tag(),
            match self.host_access {
                Access::Public => String::new(),
                host => format!("H{}", host.tag()),
            },
            match self.position {
                Position::Expression => "",
                Position::Pattern => "Pt",
            },
            match self.tail {
                Tail::Leaf => "",
                Tail::Length => "L",
            }
        )
    }

    /// The class an abbreviation cell's type names.
    pub fn target(&self) -> String {
        format!("T{}", self.head())
    }

    /// The name the path reads after the head: [`LEAF`], but where the
    /// type alone holds it, a name of the cell's own (`Tl<head>`), which no
    /// referenced assembly signs, so that the head is the type's however
    /// the existence index is asked.
    pub fn leaf(&self) -> String {
        if self.holds == Holds::Type {
            format!("Tl{}", self.head())
        } else {
            LEAF.to_string()
        }
    }

    /// The written path.
    pub fn path(&self) -> String {
        match self.tail {
            Tail::Leaf => format!("{}.{}", self.head(), self.leaf()),
            Tail::Length => format!("{}.{}.Length", self.head(), self.leaf()),
        }
    }

    fn probe_line(&self) -> String {
        match self.position {
            Position::Expression => format!("let e{} = {}\n", self.head(), self.path()),
            Position::Pattern => format!(
                "let p{} x = match x with {} -> 1 | _ -> 0\n",
                self.head(),
                self.path()
            ),
        }
    }
}

/// Every cell.
pub fn cells() -> Vec<Cell> {
    let mut out = Vec::new();
    for route in Route::ALL {
        for kind in Kind::ALL {
            for placement in [Placement::BeforeOpen, Placement::AfterOpen] {
                for holds in Holds::ALL {
                    for tail in [Tail::Leaf, Tail::Length] {
                        if tail == Tail::Length && matches!(kind, Kind::Union { .. }) {
                            continue;
                        }
                        if route == Route::Absent && holds != Holds::Type {
                            continue;
                        }
                        out.push(Cell {
                            kind,
                            placement,
                            route,
                            holds,
                            content: Content::Value,
                            tail,
                            module_access: Access::Public,
                            host_access: Access::Public,
                            position: Position::Expression,
                        });
                    }
                }
            }
        }
    }
    for content in Content::ALL.into_iter().skip(1) {
        for kind in [Kind::Class, Kind::Union { rqa: false }] {
            for placement in [Placement::BeforeOpen, Placement::AfterOpen] {
                for holds in [Holds::Both, Holds::Module] {
                    out.push(Cell {
                        kind,
                        placement,
                        route: Route::Opened,
                        holds,
                        content,
                        tail: Tail::Leaf,
                        module_access: Access::Public,
                        host_access: Access::Public,
                        position: Position::Expression,
                    });
                }
            }
        }
    }
    // The module's accessibility, and its auto-open host's.
    let accesses = [
        (Route::Opened, Access::Internal, Access::Public),
        (Route::Opened, Access::Friend, Access::Public),
        (Route::OpenedAutoOpen, Access::Internal, Access::Public),
        (Route::OpenedAutoOpen, Access::Friend, Access::Public),
        (Route::OpenedAutoOpen, Access::Public, Access::Internal),
        (Route::OpenedAutoOpen, Access::Public, Access::Friend),
    ];
    // A pattern, by each kind of type and each thing the module holds.
    for kind in Kind::ALL {
        for placement in [Placement::BeforeOpen, Placement::AfterOpen] {
            let holdings = Content::ALL
                .into_iter()
                .flat_map(|content| [(Holds::Both, content), (Holds::Module, content)])
                .chain(std::iter::once((Holds::Type, Content::Value)));
            for (holds, content) in holdings {
                out.push(Cell {
                    kind,
                    placement,
                    route: Route::Opened,
                    holds,
                    content,
                    tail: Tail::Leaf,
                    module_access: Access::Public,
                    host_access: Access::Public,
                    position: Position::Pattern,
                });
            }
        }
    }
    for (route, module_access, host_access) in accesses {
        for kind in [Kind::Class, Kind::Union { rqa: false }] {
            for placement in [Placement::BeforeOpen, Placement::AfterOpen] {
                for holds in [Holds::Both, Holds::Module] {
                    out.push(Cell {
                        kind,
                        placement,
                        route,
                        holds,
                        content: Content::Value,
                        tail: Tail::Leaf,
                        module_access,
                        host_access,
                        position: Position::Expression,
                    });
                }
            }
        }
    }
    out
}

fn name(holds: bool) -> &'static str {
    if holds { LEAF } else { "Other" }
}

/// `Generated.fs` for `tests/fixtures/module_head_env`.
pub fn fixture_source(cells: &[Cell]) -> String {
    let mut out = String::from(
        "// GENERATED by crates/sema/tests/all/common/module_head_corpus.rs — do not edit.\n",
    );
    let module = |out: &mut String, c: &Cell, indent: &str| {
        let _ = writeln!(
            out,
            "{indent}module {}{} =",
            c.module_access.keyword(),
            c.head()
        );
        let content = if c.holds.module() {
            c.content
        } else {
            Content::Value
        };
        out.push_str(&content.declare(name(c.holds.module()), &c.head(), &format!("{indent}    ")));
        out.push('\n');
    };
    let _ = write!(out, "\nnamespace {TARGETS}\n\n");
    out.push_str("type Extended() =\n    member _.X = 1\n\n");
    for c in cells
        .iter()
        .filter(|c| c.content == Content::Abbreviation && c.holds.module())
    {
        let _ = write!(out, "type Abbr{}() =\n    member _.X = 1\n\n", c.head());
    }
    let _ = write!(out, "\nnamespace {OPENED}\n\n");
    let _ = write!(out, "module {ALIAS_HEAD} =\n    let Leaf = \"m\"\n\n");
    // The modules the scenario rows' heads name ([`scenarios`]).
    for head in ["HRec", "HGlob"] {
        let _ = write!(out, "module {head} =\n    let Leaf = \"m\"\n\n");
    }
    out.push_str("module HPat =\n    type U =\n        | Leaf\n        | Spare\n\n");
    out.push_str("module HEn =\n    let Red = \"m\"\n\n");
    out.push_str("module HArg =\n    let Red = 42\n\n");
    let _ = write!(
        out,
        "\nnamespace {OPENED}.Outer\n\nmodule HOut =\n    let Leaf = \"m\"\n\n\
         \nnamespace global\n\n[<AutoOpen>]\nmodule RootAuto =\n    \
         module Acme =\n        let Leaf = \"m\"\n\n\nnamespace {OPENED}\n\n"
    );
    for c in cells.iter().filter(|c| c.route == Route::Opened) {
        module(&mut out, c, "");
    }
    for c in cells.iter().filter(|c| c.route == Route::OpenedAutoOpen) {
        let _ = writeln!(
            out,
            "[<AutoOpen>]\nmodule {}Auto{} =",
            c.host_access.keyword(),
            c.head()
        );
        module(&mut out, c, "    ");
    }
    for c in cells.iter().filter(|c| c.route == Route::NestedAutoOpen) {
        let _ = writeln!(
            out,
            "[<AutoOpen>]\nmodule Outer{0} =\n    [<AutoOpen>]\n    module Inner{0} =",
            c.head()
        );
        module(&mut out, c, "        ");
    }
    let _ = write!(out, "\nnamespace {PARENT}\n\n");
    for c in cells.iter().filter(|c| c.route == Route::Parent) {
        module(&mut out, c, "");
    }
    let (manifest_ns, manifest) = MANIFEST_MODULE
        .rsplit_once('.')
        .expect("a dotted module path");
    let _ = write!(out, "\nnamespace {manifest_ns}\n\nmodule {manifest} =\n");
    out.push_str("    let manifestMarker = 1\n\n");
    for c in cells
        .iter()
        .filter(|c| c.route == Route::AssemblyAutoOpenModule)
    {
        module(&mut out, c, "    ");
    }
    for c in cells
        .iter()
        .filter(|c| c.route == Route::AssemblyAutoOpenModuleAutoOpen)
    {
        let _ = writeln!(out, "    [<AutoOpen>]\n    module Auto{} =", c.head());
        module(&mut out, c, "        ");
    }
    let (host_ns, host) = OPENED_MODULE
        .rsplit_once('.')
        .expect("a dotted module path");
    let _ = write!(out, "\nnamespace {host_ns}\n\nmodule {host} =\n");
    out.push_str("    let hostMarker = 1\n\n");
    for c in cells
        .iter()
        .filter(|c| c.route == Route::OpenedModuleAutoOpen)
    {
        let _ = writeln!(out, "    [<AutoOpen>]\n    module Auto{} =", c.head());
        module(&mut out, c, "        ");
    }
    let _ = write!(out, "\nnamespace {ENCLOSING}\n\n");
    out.push_str("type FixtureMarker() =\n    member _.X = 1\n\n");
    for c in cells.iter().filter(|c| c.route == Route::Enclosing) {
        module(&mut out, c, "");
    }
    let _ = write!(out, "\nnamespace {IMPLICIT}\n\n");
    for c in cells.iter().filter(|c| c.route == Route::AssemblyAutoOpen) {
        module(&mut out, c, "");
    }
    let _ = write!(out, "\nnamespace {TARGETS}\n\n");
    for c in cells.iter().filter(|c| c.kind == Kind::Abbreviation) {
        let _ = write!(
            out,
            "type {}() =\n    member _.X = 1\n    static member {} = \"t\"\n\n",
            c.target(),
            if c.holds.type_() {
                c.leaf()
            } else {
                "Other".to_string()
            }
        );
    }
    let _ = write!(
        out,
        "\nnamespace {IMPLICIT}\n\n[<assembly: AutoOpen(\"{IMPLICIT}\")>]\n\
         [<assembly: AutoOpen(\"{MANIFEST_MODULE}\")>]\n\
         [<assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"{FRIEND_ASM}\")>]\n\
         do ()\n"
    );
    out
}

/// The type a cell's probe file declares.
fn declare(out: &mut String, c: &Cell) {
    let head = c.head();
    let leaf = if c.holds.type_() {
        c.leaf()
    } else {
        "Other".to_string()
    };
    let rqa = |rqa: bool| {
        if rqa {
            "[<RequireQualifiedAccess>]\n"
        } else {
            ""
        }
    };
    let _ = match c.kind {
        Kind::Class => write!(
            out,
            "type {head}() =\n    member _.X = 1\n    static member {leaf} = \"t\"\n\n"
        ),
        Kind::Record { rqa: r } => write!(
            out,
            "{}type {head} =\n    {{ F : int }}\n    static member {leaf} = \"t\"\n\n",
            rqa(r)
        ),
        Kind::Union { rqa: r } => write!(
            out,
            "{}type {head} =\n    | {leaf}\n    | Spare\n\n",
            rqa(r)
        ),
        Kind::Abbreviation => write!(out, "type {head} = {TARGETS}.{}\n\n", c.target()),
        Kind::Alias => write!(
            out,
            "module Real{head} =\n    let {leaf} = \"t\"\n\nmodule {head} = Real{head}\n\n"
        ),
    };
}

/// One probe file and the cells it holds.
pub struct Probe {
    pub file: String,
    pub source: String,
    pub cells: Vec<Cell>,
}

/// The probe files: [`Route::OpenedModuleAutoOpen`]'s cells in one that
/// opens [`OPENED_MODULE`], the [`Access::Friend`] cells in
/// [`PROBE_FRIEND_FILE`], and every other cell in one that opens [`OPENED`].
/// The first are apart because opening an assembly module is itself a
/// perturbation of every head in the file after it, which would mask the
/// other cells; the friend cells, because friendship is the probe
/// assembly's, and so its file's name.
pub fn probes(cells: &[Cell]) -> Vec<Probe> {
    let (module, namespace): (Vec<Cell>, Vec<Cell>) = cells
        .iter()
        .partition(|c| c.route == Route::OpenedModuleAutoOpen);
    let (friend, namespace): (Vec<Cell>, Vec<Cell>) = namespace
        .into_iter()
        .partition(|c| c.module_access == Access::Friend || c.host_access == Access::Friend);
    let (pattern, namespace): (Vec<Cell>, Vec<Cell>) = namespace
        .into_iter()
        .partition(|c| c.position == Position::Pattern);
    vec![
        probe(PROBE_FILE, "Probe", OPENED, namespace),
        probe(PROBE_MODULE_FILE, "ProbeModule", OPENED_MODULE, module),
        probe(PROBE_FRIEND_FILE, "ProbeFriend", OPENED, friend),
        probe(PROBE_PATTERN_FILE, "ProbePattern", OPENED, pattern),
    ]
}

/// A probe file: the types written before its `open`, the `open`, those
/// after it, and then one line per cell.
fn probe(file: &str, module: &str, opened: &str, cells: Vec<Cell>) -> Probe {
    let mut out = format!("module {ENCLOSING}.{module}\n\nlet probeAnchor = 1\n\n");
    for c in cells
        .iter()
        .filter(|c| c.placement == Placement::BeforeOpen)
    {
        declare(&mut out, c);
    }
    let _ = write!(out, "open {opened}\n\n");
    for c in cells.iter().filter(|c| c.placement == Placement::AfterOpen) {
        declare(&mut out, c);
    }
    for c in &cells {
        out.push_str(&c.probe_line());
    }
    Probe {
        file: file.to_string(),
        source: out,
        cells,
    }
}

/// The byte range of a cell's `H.Leaf` (the head and `Leaf`, without any
/// tail after it) in the probe, and of its `Leaf`.
pub fn probe_spans(probe: &str, cell: &Cell) -> ((usize, usize), (usize, usize)) {
    let line = cell.probe_line();
    let at = probe.rfind(&line).expect("the probe holds the cell's line");
    let start = at + line.find(&cell.path()).expect("the line writes the path");
    let leaf = cell.leaf();
    let end = start + cell.head().len() + 1 + leaf.len();
    ((start, end), (end - leaf.len(), end))
}

/// A wrong answer a scope-reading rule could give, put to F# as a probe of
/// its own: the file's type `H` and `H.Leaf`, beside a referenced module `H`
/// holding `Leaf` that reaches the head by a way the walk does not model.
pub struct Scenario {
    pub key: &'static str,
    /// Files before the probe in Compile order: name and source.
    pub earlier: Vec<(&'static str, String)>,
    /// The probe file's name.
    pub file: &'static str,
    pub source: String,
    /// The path whose last segment is graded.
    pub path: &'static str,
}

/// Every [`Scenario`].
pub fn scenarios() -> Vec<Scenario> {
    vec![
        // An `open` below the use in a `module rec`, which F# applies to the
        // whole group (#2223).
        Scenario {
            key: "rec-open-below",
            earlier: Vec::new(),
            file: "ScenarioRec.fs",
            source: format!(
                "module rec ScenarioRec\n\ntype HRec() =\n    static member Leaf = \"t\"\n\n\
                 let e = HRec.Leaf\n\nopen {OPENED}\n"
            ),
            path: "HRec.Leaf",
        },
        // `open Acme`, where the library's root `[<AutoOpen>]` module holds
        // `module Acme`.
        Scenario {
            key: "root-auto-open",
            earlier: Vec::new(),
            file: "ScenarioAcme.fs",
            source: "module ScenarioAcme\n\ntype Acme() =\n    static member Leaf = \"t\"\n\n\
                     open Acme\n\nlet e = Acme.Leaf\n"
                .to_string(),
            path: "Acme.Leaf",
        },
        // An `open` in a `namespace global` block, the use in a later block.
        Scenario {
            key: "global-block-open",
            earlier: Vec::new(),
            file: "ScenarioGlobal.fs",
            source: format!(
                "namespace global\n\nopen {OPENED}\n\nnamespace ScenarioGlobal\n\n\
                 type HGlob() =\n    static member Leaf = \"t\"\n\n\
                 module Use =\n    let e = HGlob.Leaf\n"
            ),
            path: "HGlob.Leaf",
        },
        // `Outer.H.Leaf`, where an opened namespace has a child namespace
        // `Outer` holding `H`.
        Scenario {
            key: "child-namespace",
            earlier: Vec::new(),
            file: "ScenarioOuter.fs",
            source: format!(
                "module ScenarioOuter\n\nopen {OPENED}\n\nmodule Outer =\n    \
                 type HOut() =\n        static member Leaf = \"t\"\n\n\
                 let e = Outer.HOut.Leaf\n"
            ),
            path: "Outer.HOut.Leaf",
        },
        // A union's case in a pattern, beside an opened module holding a
        // case of that name.
        Scenario {
            key: "pattern-case",
            earlier: Vec::new(),
            file: "ScenarioPattern.fs",
            source: format!(
                "module ScenarioPattern\n\nopen {OPENED}\n\ntype HPat =\n    | Leaf\n    | Other\n\n\
                 let f x =\n    match x with\n    | HPat.Leaf -> 1\n    | _ -> 0\n"
            ),
            path: "HPat.Leaf",
        },
        // A union's case as an active pattern's argument, which FCS reads as
        // an expression, beside an opened module holding a value of its name.
        Scenario {
            key: "active-pattern-argument",
            earlier: Vec::new(),
            file: "ScenarioApArg.fs",
            source: format!(
                "module ScenarioApArg\n\nopen {OPENED}\n\ntype HArg =\n    | Red\n    | Blue\n\n\
                 module A =\n    let (|Is|_|) v x = if v = x then Some () else None\n\n\
                 let f x = match x with A.Is HArg.Red -> 1 | _ -> 0\n"
            ),
            path: "HArg.Red",
        },
        // An active pattern's argument naming an earlier file's union case,
        // beside FSharp.Core's `List` module, which holds `isEmpty`.
        Scenario {
            key: "active-pattern-argument-earlier-file",
            earlier: vec![(
                "ScenarioListType.fs",
                "namespace N\n\n[<RequireQualifiedAccess>]\ntype List =\n    | isEmpty\n    | Other\n"
                    .to_string(),
            )],
            file: "ScenarioListProbe.fs",
            source: "module N.Probe\n\nmodule A =\n    let (|Is|_|) v x = if v = x then Some () else None\n\n\
                     let f x = match x with A.Is List.isEmpty -> 1 | _ -> 0\n"
                .to_string(),
            path: "List.isEmpty",
        },
        // An active pattern named without a qualifier, its argument a union
        // case beside an opened module holding a value of its name.
        Scenario {
            key: "active-pattern-unqualified",
            earlier: Vec::new(),
            file: "ScenarioApBare.fs",
            source: format!(
                "module ScenarioApBare\n\nopen {OPENED}\n\ntype HArg =\n    | Red\n    | Blue\n\n\
                 let (|Is|_|) v x = if v = x then Some () else None\n\n\
                 let f x = match x with Is HArg.Red -> 1 | _ -> 0\n"
            ),
            path: "HArg.Red",
        },
        // A function's own parameter pattern: a pattern, so the type's case,
        // as F# binds it.
        Scenario {
            key: "function-parameter",
            earlier: Vec::new(),
            file: "ScenarioParam.fs",
            source: format!(
                "module ScenarioParam\n\nopen {OPENED}\n\ntype HArg =\n    | Red\n    | Blue\n\n\
                 let f (HArg.Red) = 1\n"
            ),
            path: "HArg.Red",
        },
        // A union case's nested pattern: a pattern too.
        Scenario {
            key: "case-argument",
            earlier: Vec::new(),
            file: "ScenarioCaseArg.fs",
            source: format!(
                "module ScenarioCaseArg\n\nopen {OPENED}\n\ntype HArg =\n    | Red\n    | Blue\n\n\
                 let f x = match x with Some HArg.Red -> 1 | _ -> 0\n"
            ),
            path: "HArg.Red",
        },
        // An enum's case, beside an opened module holding a value of its name.
        Scenario {
            key: "enum-case",
            earlier: Vec::new(),
            file: "ScenarioEnum.fs",
            source: format!(
                "module ScenarioEnum\n\nopen {OPENED}\n\ntype HEn =\n    | Red = 0\n    | Blue = 1\n\n\
                 let e = HEn.Red\n"
            ),
            path: "HEn.Red",
        },
        // The plain case, for contrast: the type's own path with no module of
        // its name anywhere.
        Scenario {
            key: "no-module",
            earlier: Vec::new(),
            file: "ScenarioPlain.fs",
            source: "module ScenarioPlain\n\ntype HNone() =\n    static member Leaf = \"t\"\n\n\
                     let e = HNone.Leaf\n"
                .to_string(),
            path: "HNone.Leaf",
        },
    ]
}
