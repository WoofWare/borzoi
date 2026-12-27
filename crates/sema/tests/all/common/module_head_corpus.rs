//! The **module-head corpus** behind `opened_module_head_grid` (#1996): a
//! referenced assembly's module `H`, in scope by one route, against a type
//! `H` the probe file declares, at an expression path `H.Leaf` or
//! `H.Leaf.Length`.
//!
//! At an expression's written head FCS searches every module in scope before
//! any type (`ResolveExprLongIdentPrim`: `moduleSearch`, then `tyconSearch`),
//! so where the module holds `Leaf` it takes the path, wherever the type is
//! written. The dimensions:
//!
//! - the **kind** of the file's type ([`Kind`]): a class or a record with a
//!   static `Leaf`, a union with a case `Leaf`, each union and record with
//!   `[<RequireQualifiedAccess>]` or not, and an abbreviation of a referenced
//!   class with a static `Leaf`;
//! - where the type is written ([`Placement`]): before the probe's `open` or
//!   after it;
//! - the module's **route** into scope ([`Route`]): a namespace the probe
//!   opens, an `[<AutoOpen>]` module of it, an `[<AutoOpen>]` module of a
//!   module the probe opens, the probe's enclosing namespace, and a namespace
//!   an `[<assembly: AutoOpen>]` names;
//! - which of the two holds `Leaf` ([`Holds`]): both, the module or the type
//!   (with neither, nothing binds and the probe would not check);
//! - the **tail** ([`Tail`]): `H.Leaf`, or `H.Leaf.Length` after it, where
//!   every `Leaf` is a string (a union case has no `Length`, so union kinds
//!   are probed without it).
//!
//! Every cell has a head of its own, `H<key>`, so one fixture assembly holds
//! them all, and two probe files ([`probes`]).

use std::fmt::Write as _;

/// The fixture's `<AssemblyName>`.
pub const ASM: &str = "SemaModuleHeadFixture";
/// The namespace the probe opens.
pub const OPENED: &str = "ModHead.Opened";
/// The probe's enclosing namespace, which the fixture also declares.
pub const ENCLOSING: &str = "ModHead.Enclosing";
/// The fixture's namespace-shaped `[<assembly: AutoOpen>]` target.
pub const IMPLICIT: &str = "ModHead.Implicit";
/// The module the probe opens, whose `[<AutoOpen>]` modules hold
/// [`Route::OpenedModuleAutoOpen`]'s modules.
pub const OPENED_MODULE: &str = "ModHead.Hosts.HostMod";
/// The namespace of the classes the abbreviations name.
pub const TARGETS: &str = "ModHead.Targets";
/// The name of the probe file that opens [`OPENED`].
pub const PROBE_FILE: &str = "ModuleHeadProbe.fs";
/// The name of the probe file that opens [`OPENED_MODULE`].
pub const PROBE_MODULE_FILE: &str = "ModuleHeadModuleProbe.fs";
/// The name every path reads after its head.
pub const LEAF: &str = "Leaf";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Class,
    Record { rqa: bool },
    Union { rqa: bool },
    Abbreviation,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::Class,
        Kind::Record { rqa: false },
        Kind::Record { rqa: true },
        Kind::Union { rqa: false },
        Kind::Union { rqa: true },
        Kind::Abbreviation,
    ];

    fn tag(self) -> &'static str {
        match self {
            Kind::Class => "c",
            Kind::Record { rqa: false } => "r",
            Kind::Record { rqa: true } => "rq",
            Kind::Union { rqa: false } => "u",
            Kind::Union { rqa: true } => "uq",
            Kind::Abbreviation => "a",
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
}

impl Route {
    pub const ALL: [Route; 5] = [
        Route::Opened,
        Route::OpenedAutoOpen,
        Route::OpenedModuleAutoOpen,
        Route::Enclosing,
        Route::AssemblyAutoOpen,
    ];

    fn tag(self) -> &'static str {
        match self {
            Route::Opened => "O",
            Route::OpenedAutoOpen => "A",
            Route::OpenedModuleAutoOpen => "D",
            Route::Enclosing => "E",
            Route::AssemblyAutoOpen => "I",
        }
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
    pub tail: Tail,
}

impl Cell {
    /// The cell's own head, `H` and its dimensions' tags.
    pub fn head(&self) -> String {
        format!(
            "H{}{}{}{}{}",
            self.route.tag(),
            self.kind.tag(),
            match self.placement {
                Placement::BeforeOpen => "B",
                Placement::AfterOpen => "A",
            },
            self.holds.tag(),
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

    /// The written path.
    pub fn path(&self) -> String {
        match self.tail {
            Tail::Leaf => format!("{}.{LEAF}", self.head()),
            Tail::Length => format!("{}.{LEAF}.Length", self.head()),
        }
    }

    fn probe_line(&self) -> String {
        format!("let e{} = {}\n", self.head(), self.path())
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
                        out.push(Cell {
                            kind,
                            placement,
                            route,
                            holds,
                            tail,
                        });
                    }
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
        let _ = write!(
            out,
            "{indent}module {} =\n{indent}    let {} = \"m\"\n\n",
            c.head(),
            name(c.holds.module())
        );
    };
    let _ = write!(out, "\nnamespace {OPENED}\n\n");
    for c in cells.iter().filter(|c| c.route == Route::Opened) {
        module(&mut out, c, "");
    }
    for c in cells.iter().filter(|c| c.route == Route::OpenedAutoOpen) {
        let _ = writeln!(out, "[<AutoOpen>]\nmodule Auto{} =", c.head());
        module(&mut out, c, "    ");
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
            name(c.holds.type_())
        );
    }
    let _ = write!(
        out,
        "\nnamespace {IMPLICIT}\n\n[<assembly: AutoOpen(\"{IMPLICIT}\")>]\ndo ()\n"
    );
    out
}

/// The type a cell's probe file declares.
fn declare(out: &mut String, c: &Cell) {
    let head = c.head();
    let leaf = name(c.holds.type_());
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
    };
}

/// One probe file and the cells it holds.
pub struct Probe {
    pub file: String,
    pub source: String,
    pub cells: Vec<Cell>,
}

/// The probe files: [`Route::OpenedModuleAutoOpen`]'s cells in one that
/// opens [`OPENED_MODULE`], every other cell in one that opens [`OPENED`].
/// They are apart because opening an assembly module is itself a perturbation
/// of every head in the file after it, which would mask the other cells.
pub fn probes(cells: &[Cell]) -> Vec<Probe> {
    let (module, namespace): (Vec<Cell>, Vec<Cell>) = cells
        .iter()
        .partition(|c| c.route == Route::OpenedModuleAutoOpen);
    vec![
        probe(PROBE_FILE, "Probe", OPENED, namespace),
        probe(PROBE_MODULE_FILE, "ProbeModule", OPENED_MODULE, module),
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
    let end = start + cell.head().len() + 1 + LEAF.len();
    ((start, end), (end - LEAF.len(), end))
}
