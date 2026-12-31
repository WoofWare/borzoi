//! The **head corpus**: every unordered pair of the scopes that can supply the
//! head `H` of a two-segment path `H.Leaf`, each crossed with whether it holds
//! `Leaf`, in expression, pattern and type position — the F# sources of the two
//! fixture assemblies and the two project files `dotted_head_order_grid`
//! grades, generated from [`Provider`] so the F# universe and the Rust side
//! cannot drift apart (the `tier_corpus` pattern).
//!
//! FCS reads one environment of tables, each written in turn by an imported
//! assembly (in reference order), the earlier files, the enclosing namespace,
//! and then this file's opens and declarations; a dotted path tries each module
//! or namespace of the head's name, newest first, until one supplies the rest
//! (`ResolveLongIdentAsModuleOrNamespaceThen`). We have no such order, so the
//! grid puts exactly two providers of one head in contention, gives every cell
//! a head of its own, and lets one project per reference order hold them all.
//!
//! [`Provider`] is the closed list. Where two providers cannot be declared
//! together — two types of one name in one namespace, or two modules of one
//! name in one module — the pair is left out ([`compatible`]); F# rejects the
//! declaration itself, so the pair has no answer to grade.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// The `<AssemblyName>` of the contributor fixture.
pub const CONTRIBUTOR_ASM: &str = "SemaHeadOrderFixture";
/// The `<AssemblyName>` of the decoy fixture: the root-namespace providers,
/// in an assembly of their own so the reference order can move them.
pub const DECOY_ASM: &str = "SemaHeadOrderDecoyFixture";

/// The namespace an explicit `open` names, in the fixture and in the earlier
/// file alike.
pub const OPENED: &str = "Head.Opened";
/// The fixture's namespace-shaped `[<assembly: AutoOpen>]` target.
pub const IMPLICIT: &str = "Head.Implicit";
/// The probe file's own module, `Head.Enclosing.Probe`.
pub const PROBE_MODULE: &str = "Probe";
/// The earlier file's `[<AutoOpen>]` module, in the enclosing namespace of a
/// [`Universe`] that declares one.
pub const EARLIER_AUTO: &str = "EarlierAuto";
/// The probe file's own `[<AutoOpen>]` module, nested in [`PROBE_MODULE`] in a
/// [`Universe`] that declares one.
pub const THIS_AUTO: &str = "ThisAuto";

/// The tail every probe writes after its head.
pub const LEAF: &str = "Leaf";

/// Where the path is written.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Position {
    /// `let e = H.Leaf`.
    Expr,
    /// `match x with H.Leaf -> 1 | _ -> 0`.
    Pattern,
    /// `let t (x : H.Leaf) = x`.
    Type,
}

impl Position {
    pub const ALL: [Position; 3] = [Position::Expr, Position::Pattern, Position::Type];

    fn tag(self) -> char {
        match self {
            Position::Expr => 'E',
            Position::Pattern => 'P',
            Position::Type => 'T',
        }
    }
}

/// One scope that can supply the head of `H.Leaf`. The closed list the grid
/// crosses.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Provider {
    /// `module H` in the fixture's [`OPENED`], which the probe `open`s.
    OpenedModule,
    /// `type H` (a class with a static member) in the fixture's [`OPENED`].
    OpenedClass,
    /// `module H` in the fixture's copy of the cell's enclosing namespace
    /// ([`Universe::enclosing`]): the enclosing namespace's assembly half.
    EnclosingAssembly,
    /// `module H` in the fixture's [`IMPLICIT`], an `[<assembly: AutoOpen>]`
    /// namespace: an implicit open.
    ImplicitOpen,
    /// `module H` at the decoy fixture's root.
    AssemblyRoot,
    /// `module H` in an earlier file's [`OPENED`].
    EarlierOpened,
    /// `module H` in an earlier file's enclosing namespace.
    EarlierEnclosing,
    /// `module H` in an earlier file's root namespace.
    EarlierRoot,
    /// A class `type H` with a static member, in an earlier file's
    /// enclosing namespace.
    EarlierClass,
    /// A record `type H` with a static member, in an earlier file's
    /// enclosing namespace.
    EarlierRecord,
    /// A union `type H`, in an earlier file's enclosing namespace.
    EarlierUnion,
    /// An enum `type H`, in an earlier file's enclosing namespace.
    EarlierEnum,
    /// `module H` nested in the probe's own module, written before its `open`.
    ThisBefore,
    /// `module H` nested in the probe's own module, written after its `open`.
    ThisAfter,
    /// A class `type H` with a static member, in the probe's own module.
    ThisStatic,
    /// A union `type H` in the probe's own module.
    ThisUnion,
    /// An enum `type H` in the probe's own module.
    ThisEnum,
    /// `module H` nested in [`THIS_AUTO`], an `[<AutoOpen>]` module of the
    /// probe's own module.
    ThisAutoOpen,
    /// `module H` nested in [`EARLIER_AUTO`], an earlier file's
    /// `[<AutoOpen>]` module in enclosing namespace.
    EarlierAutoOpen,
}

/// The shape a provider declares `H` as, which decides what holding `Leaf`
/// means in each position.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Shape {
    Module,
    Class,
    Record,
    Union,
    Enum,
}

/// Where a provider's declaration is written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Site {
    Contributor,
    Decoy,
    Earlier,
    Probe,
}

impl Provider {
    pub const ALL: [Provider; 19] = [
        Provider::OpenedModule,
        Provider::OpenedClass,
        Provider::EnclosingAssembly,
        Provider::ImplicitOpen,
        Provider::AssemblyRoot,
        Provider::EarlierOpened,
        Provider::EarlierEnclosing,
        Provider::EarlierRoot,
        Provider::EarlierClass,
        Provider::EarlierRecord,
        Provider::EarlierUnion,
        Provider::EarlierEnum,
        Provider::ThisBefore,
        Provider::ThisAfter,
        Provider::ThisStatic,
        Provider::ThisUnion,
        Provider::ThisEnum,
        Provider::ThisAutoOpen,
        Provider::EarlierAutoOpen,
    ];

    /// The two letters that name this provider inside a head and a manifest
    /// line.
    pub fn tag(self) -> &'static str {
        match self {
            Provider::OpenedModule => "Om",
            Provider::OpenedClass => "Oc",
            Provider::EnclosingAssembly => "Ea",
            Provider::ImplicitOpen => "Im",
            Provider::AssemblyRoot => "Ro",
            Provider::EarlierOpened => "Fo",
            Provider::EarlierEnclosing => "Fe",
            Provider::EarlierRoot => "Fr",
            Provider::EarlierClass => "Tc",
            Provider::EarlierRecord => "Tr",
            Provider::EarlierUnion => "Tu",
            Provider::EarlierEnum => "Te",
            Provider::ThisBefore => "Mb",
            Provider::ThisAfter => "Ma",
            Provider::ThisStatic => "Ys",
            Provider::ThisUnion => "Yu",
            Provider::ThisEnum => "Ye",
            Provider::ThisAutoOpen => "Ap",
            Provider::EarlierAutoOpen => "Aq",
        }
    }

    fn shape(self) -> Shape {
        match self {
            Provider::OpenedClass | Provider::EarlierClass | Provider::ThisStatic => Shape::Class,
            Provider::EarlierRecord => Shape::Record,
            Provider::EarlierUnion | Provider::ThisUnion => Shape::Union,
            Provider::EarlierEnum | Provider::ThisEnum => Shape::Enum,
            _ => Shape::Module,
        }
    }

    fn site(self) -> Site {
        match self {
            Provider::OpenedModule
            | Provider::OpenedClass
            | Provider::EnclosingAssembly
            | Provider::ImplicitOpen => Site::Contributor,
            Provider::AssemblyRoot => Site::Decoy,
            Provider::EarlierOpened
            | Provider::EarlierEnclosing
            | Provider::EarlierRoot
            | Provider::EarlierClass
            | Provider::EarlierRecord
            | Provider::EarlierUnion
            | Provider::EarlierEnum
            | Provider::EarlierAutoOpen => Site::Earlier,
            Provider::ThisBefore
            | Provider::ThisAfter
            | Provider::ThisStatic
            | Provider::ThisUnion
            | Provider::ThisEnum
            | Provider::ThisAutoOpen => Site::Probe,
        }
    }

    /// The container this provider's `H` is declared in: a namespace (as FCS
    /// spells it, empty for the root) or a module path. Two providers with
    /// one container and one shape family collide.
    fn container(self) -> &'static str {
        match self {
            Provider::OpenedModule | Provider::OpenedClass => "asm:Head.Opened",
            Provider::EnclosingAssembly => "asm:Head.Enclosing",
            Provider::ImplicitOpen => "asm:Head.Implicit",
            Provider::AssemblyRoot => "decoy:",
            Provider::EarlierOpened => "earlier:Head.Opened",
            Provider::EarlierEnclosing
            | Provider::EarlierClass
            | Provider::EarlierRecord
            | Provider::EarlierUnion
            | Provider::EarlierEnum => "earlier:Head.Enclosing",
            Provider::EarlierRoot => "earlier:",
            Provider::EarlierAutoOpen => "earlier:Head.Enclosing.EarlierAuto",
            Provider::ThisBefore
            | Provider::ThisAfter
            | Provider::ThisStatic
            | Provider::ThisUnion
            | Provider::ThisEnum => "probe:Probe",
            Provider::ThisAutoOpen => "probe:Probe.ThisAuto",
        }
    }
}

/// An assembly declaration of a `Leaf`, as FCS's record and our answer each
/// name it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AssemblyLeaf {
    pub assembly: String,
    /// The namespace of the outermost entity it is declared in.
    pub namespace: String,
    /// The compiled names of the entities it is declared in, outermost first.
    pub declaring: Vec<String>,
    /// Whether the innermost of those is a module.
    pub in_module: bool,
    /// Its own name.
    pub name: String,
}

/// Whether two distinct providers can declare one head together. A container
/// holds at most one type and one module of a name: F# rejects a second type
/// or a second module (FS0037), and gives a module sharing a type's name the
/// implicit `Module` suffix, which is legal and graded.
pub fn compatible(a: Provider, b: Provider) -> bool {
    a.container() != b.container() || ((a.shape() == Shape::Module) != (b.shape() == Shape::Module))
}

/// One provider in a cell, and whether it holds `Leaf`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Contender {
    pub provider: Provider,
    pub holds: bool,
}

/// One cell: a head of its own, the position it is probed in, and its one or
/// two contenders.
#[derive(Clone, Debug)]
pub struct Cell {
    pub head: String,
    pub position: Position,
    pub contenders: Vec<Contender>,
}

impl Cell {
    /// The key a cell's line is recorded under, per reference order.
    pub fn key(&self, order: &str) -> String {
        format!("{}/{order}", self.head)
    }

    pub fn is_single(&self) -> bool {
        self.contenders.len() == 1
    }
}

/// Which of the two project `[<AutoOpen>]` modules a cell's program
/// declares. A project `[<AutoOpen>]` module is a scope of its own whatever it
/// holds (a guard may ask whether one is there at all), so a cell sees one
/// only when one of its providers lives in it: each universe is a probe file
/// and an enclosing namespace of its own, and a cell is probed in the one its
/// providers need.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct Universe {
    /// The probe file declares [`THIS_AUTO`].
    pub this_auto: bool,
    /// The earlier file declares [`EARLIER_AUTO`] in the enclosing namespace.
    pub earlier_auto: bool,
}

impl Universe {
    pub const ALL: [Universe; 4] = [
        Universe {
            this_auto: false,
            earlier_auto: false,
        },
        Universe {
            this_auto: true,
            earlier_auto: false,
        },
        Universe {
            this_auto: false,
            earlier_auto: true,
        },
        Universe {
            this_auto: true,
            earlier_auto: true,
        },
    ];

    /// The probe file's enclosing namespace, which the fixture and the earlier
    /// file also declare.
    pub fn enclosing(self) -> &'static str {
        match (self.this_auto, self.earlier_auto) {
            (false, false) => "Head.Enclosing",
            (true, false) => "Head.EnclosingAp",
            (false, true) => "Head.EnclosingAq",
            (true, true) => "Head.EnclosingApAq",
        }
    }

    /// The probe file's name.
    pub fn probe_file(self) -> &'static str {
        match (self.this_auto, self.earlier_auto) {
            (false, false) => "HeadProbe.fs",
            (true, false) => "HeadProbeAp.fs",
            (false, true) => "HeadProbeAq.fs",
            (true, true) => "HeadProbeApAq.fs",
        }
    }
}

impl Cell {
    /// The universe this cell is probed in.
    pub fn universe(&self) -> Universe {
        let has = |p: Provider| self.contenders.iter().any(|c| c.provider == p);
        Universe {
            this_auto: has(Provider::ThisAutoOpen),
            earlier_auto: has(Provider::EarlierAutoOpen),
        }
    }
}

/// The cells probed in `universe`.
pub fn cells_in(cells: &[Cell], universe: Universe) -> Vec<Cell> {
    cells
        .iter()
        .filter(|c| c.universe() == universe)
        .cloned()
        .collect()
}

/// Every cell: per position, each provider alone holding `Leaf` (nothing
/// contends, so FCS's answer is that provider's or nothing), and each
/// compatible unordered pair in the three ways at least one of them holds it.
pub fn cells() -> Vec<Cell> {
    let mut out = Vec::new();
    for position in Position::ALL {
        for (i, &a) in Provider::ALL.iter().enumerate() {
            out.push(cell(
                position,
                &[Contender {
                    provider: a,
                    holds: true,
                }],
            ));
            for &b in &Provider::ALL[i + 1..] {
                if !compatible(a, b) {
                    continue;
                }
                for (ha, hb) in [(true, true), (true, false), (false, true)] {
                    out.push(cell(
                        position,
                        &[
                            Contender {
                                provider: a,
                                holds: ha,
                            },
                            Contender {
                                provider: b,
                                holds: hb,
                            },
                        ],
                    ));
                }
            }
        }
    }
    out
}

fn cell(position: Position, contenders: &[Contender]) -> Cell {
    let mut head = format!("H{}", position.tag());
    for c in contenders {
        head.push_str(c.provider.tag());
        head.push(if c.holds { '1' } else { '0' });
    }
    Cell {
        head,
        position,
        contenders: contenders.to_vec(),
    }
}

/// Where each provider's `Leaf` (when it holds one) is declared in a
/// **project** file: `(file name, byte offset of the identifier)` to the
/// provider, keyed per cell head. FCS and the resolver both name a project
/// declaration by its identifier's range, so this is how either side's
/// answer is read back as a provider.
pub type LeafSites = BTreeMap<(String, usize), (String, Provider)>;

/// The body `H` holds for one contender at one position, at `indent`, with the
/// byte offset of `Leaf` inside it when it holds one.
fn body(shape: Shape, position: Position, holds: bool, indent: &str) -> (String, Option<usize>) {
    let name = if holds { LEAF } else { "Other" };
    let (text, needle) = match shape {
        Shape::Module => match (position, holds) {
            (Position::Pattern, true) => (
                format!("{indent}[<Literal>]\n{indent}let {name} = 1\n"),
                format!("let {name}"),
            ),
            (Position::Type, true) => (
                format!("{indent}type {name}() =\n{indent}    member _.X = 1\n"),
                format!("type {name}"),
            ),
            _ => (format!("{indent}let {name} = 1\n"), format!("let {name}")),
        },
        Shape::Class | Shape::Record => (
            format!("{indent}static member {name} = 1\n"),
            format!("member {name}"),
        ),
        Shape::Union => (
            format!("{indent}| {name}\n{indent}| Spare\n"),
            format!("| {name}"),
        ),
        Shape::Enum => (
            format!("{indent}| {name} = 1\n{indent}| Spare = 2\n"),
            format!("| {name}"),
        ),
    };
    let at = holds
        .then(|| text.find(&needle).expect("the body writes its name") + needle.len() - name.len());
    (text, at)
}

/// Appends one contender's declaration of `head` at `indent` to `out`, and
/// returns the byte offset of its `Leaf` in `out` when it holds one.
fn declare(
    out: &mut String,
    head: &str,
    c: Contender,
    position: Position,
    indent: &str,
) -> Option<usize> {
    let shape = c.provider.shape();
    let inner = format!("{indent}    ");
    let header = match shape {
        Shape::Module => format!("{indent}module {head} =\n"),
        Shape::Class => format!("{indent}type {head}() =\n{inner}member _.X = 1\n"),
        Shape::Record => format!("{indent}type {head} =\n{inner}{{ F : int }}\n"),
        Shape::Union | Shape::Enum => format!("{indent}type {head} =\n"),
    };
    out.push_str(&header);
    let (text, at) = body(shape, position, c.holds, &inner);
    let base = out.len();
    out.push_str(&text);
    at.map(|a| base + a)
}

/// Every contender of `provider` across the cells, with its cell.
fn contenders_of(cells: &[Cell], provider: Provider) -> Vec<(&Cell, Contender)> {
    cells
        .iter()
        .flat_map(|cell| {
            cell.contenders
                .iter()
                .filter(move |c| c.provider == provider)
                .map(move |c| (cell, *c))
        })
        .collect()
}

/// Appends every declaration `provider` makes across the cells, at `indent`,
/// recording each project `Leaf` in `sites` under `file`.
fn declare_all(
    out: &mut String,
    cells: &[Cell],
    provider: Provider,
    indent: &str,
    file: Option<&str>,
    sites: &mut LeafSites,
) {
    for (cell, c) in contenders_of(cells, provider) {
        let at = declare(out, &cell.head, c, cell.position, indent);
        if let (Some(file), Some(at)) = (file, at) {
            sites.insert((file.to_string(), at), (cell.head.clone(), provider));
        }
    }
}

/// `Generated.fs` for `tests/fixtures/head_order_env`, the contributor.
pub fn contributor_source(cells: &[Cell]) -> String {
    let mut sites = LeafSites::new();
    let mut out = String::from(
        "// GENERATED by crates/sema/tests/all/common/head_corpus.rs — do not edit.\n",
    );
    let _ = write!(out, "\nnamespace {OPENED}\n\n");
    for p in [Provider::OpenedModule, Provider::OpenedClass] {
        declare_all(&mut out, cells, p, "", None, &mut sites);
    }
    for universe in Universe::ALL {
        let _ = write!(out, "\nnamespace {}\n\n", universe.enclosing());
        // F# has no empty namespace block worth the name, so each holds a
        // marker whatever the cells declare.
        out.push_str("type UniverseMarker() =\n    member _.X = 1\n\n");
        declare_all(
            &mut out,
            &cells_in(cells, universe),
            Provider::EnclosingAssembly,
            "",
            None,
            &mut sites,
        );
    }
    let _ = write!(out, "\nnamespace {IMPLICIT}\n\n");
    declare_all(
        &mut out,
        cells,
        Provider::ImplicitOpen,
        "",
        None,
        &mut sites,
    );
    let _ = write!(
        out,
        "\nnamespace {IMPLICIT}\n\n[<assembly: AutoOpen(\"{IMPLICIT}\")>]\ndo ()\n"
    );
    out
}

/// `Generated.fs` for `tests/fixtures/head_order_decoy_env`, the root
/// providers.
pub fn decoy_source(cells: &[Cell]) -> String {
    let mut sites = LeafSites::new();
    let mut out = String::from(
        "// GENERATED by crates/sema/tests/all/common/head_corpus.rs — do not edit.\n\
         \nnamespace global\n\n",
    );
    declare_all(
        &mut out,
        cells,
        Provider::AssemblyRoot,
        "",
        None,
        &mut sites,
    );
    out
}

/// The earlier project file's name.
pub const EARLIER_FILE: &str = "HeadEarlier.fs";

/// The project files, the earlier one first and then each [`Universe`]'s
/// probe file, and where each project `Leaf` is.
pub fn project_sources(cells: &[Cell]) -> (Vec<(String, String)>, LeafSites) {
    let mut sites = LeafSites::new();
    let earlier_file = Some(EARLIER_FILE);

    let mut earlier = String::new();
    let _ = write!(earlier, "namespace {OPENED}\n\n");
    earlier.push_str("type UniverseMarker() =\n    member _.X = 1\n\n");
    declare_all(
        &mut earlier,
        cells,
        Provider::EarlierOpened,
        "",
        earlier_file,
        &mut sites,
    );
    for universe in Universe::ALL {
        let here = cells_in(cells, universe);
        let _ = write!(earlier, "\nnamespace {}\n\n", universe.enclosing());
        earlier.push_str("type EarlierMarker() =\n    member _.X = 1\n\n");
        for p in [
            Provider::EarlierEnclosing,
            Provider::EarlierClass,
            Provider::EarlierRecord,
            Provider::EarlierUnion,
            Provider::EarlierEnum,
        ] {
            declare_all(&mut earlier, &here, p, "", earlier_file, &mut sites);
        }
        if universe.earlier_auto {
            let _ = write!(
                earlier,
                "\n[<AutoOpen>]\nmodule {EARLIER_AUTO} =\n    let AutoMarker = 1\n"
            );
            declare_all(
                &mut earlier,
                &here,
                Provider::EarlierAutoOpen,
                "    ",
                earlier_file,
                &mut sites,
            );
        }
    }
    earlier.push_str("\nnamespace global\n\n");
    earlier.push_str("type EarlierRootMarker() =\n    member _.X = 1\n\n");
    declare_all(
        &mut earlier,
        cells,
        Provider::EarlierRoot,
        "",
        earlier_file,
        &mut sites,
    );

    let mut files = vec![(EARLIER_FILE.to_string(), earlier)];
    for universe in Universe::ALL {
        let here = cells_in(cells, universe);
        let file = Some(universe.probe_file());
        let mut probe = format!("module {}.{PROBE_MODULE}\n\n", universe.enclosing());
        probe.push_str("let probeAnchor = 1\n\n");
        declare_all(
            &mut probe,
            &here,
            Provider::ThisBefore,
            "",
            file,
            &mut sites,
        );
        let _ = write!(probe, "\nopen {OPENED}\n\n");
        for p in [
            Provider::ThisAfter,
            Provider::ThisStatic,
            Provider::ThisUnion,
            Provider::ThisEnum,
        ] {
            declare_all(&mut probe, &here, p, "", file, &mut sites);
        }
        if universe.this_auto {
            let _ = write!(
                probe,
                "\n[<AutoOpen>]\nmodule {THIS_AUTO} =\n    let AutoMarker = 1\n"
            );
            declare_all(
                &mut probe,
                &here,
                Provider::ThisAutoOpen,
                "    ",
                file,
                &mut sites,
            );
        }
        probe.push('\n');
        for cell in &here {
            probe.push_str(&probe_line(cell));
        }
        files.push((universe.probe_file().to_string(), probe));
    }
    (files, sites)
}

impl Cell {
    /// The assembly declarations of `Leaf` this cell holds, each with its
    /// provider. A module beside a class of its name is compiled with a
    /// `Module` suffix.
    pub fn assembly_leaves(&self) -> Vec<(AssemblyLeaf, Provider)> {
        let has = |p| self.contenders.iter().any(|c| c.provider == p);
        self.contenders
            .iter()
            .filter(|c| c.holds)
            .filter_map(|c| {
                let (assembly, namespace) = match c.provider {
                    Provider::OpenedModule | Provider::OpenedClass => (CONTRIBUTOR_ASM, OPENED),
                    Provider::EnclosingAssembly => (CONTRIBUTOR_ASM, self.universe().enclosing()),
                    Provider::ImplicitOpen => (CONTRIBUTOR_ASM, IMPLICIT),
                    Provider::AssemblyRoot => (DECOY_ASM, ""),
                    _ => return None,
                };
                let suffixed = c.provider == Provider::OpenedModule && has(Provider::OpenedClass);
                let head = format!("{}{}", self.head, if suffixed { "Module" } else { "" });
                let leaf = AssemblyLeaf {
                    assembly: assembly.to_string(),
                    namespace: namespace.to_string(),
                    declaring: vec![head],
                    in_module: c.provider.shape() == Shape::Module,
                    name: LEAF.to_string(),
                };
                Some((leaf, c.provider))
            })
            .collect()
    }
}

/// The probe's line for one cell.
pub fn probe_line(cell: &Cell) -> String {
    let h = &cell.head;
    match cell.position {
        Position::Expr => format!("let e{h} = {h}.{LEAF}\n"),
        Position::Pattern => {
            format!("let p{h} x =\n    match x with\n    | {h}.{LEAF} -> 1\n    | _ -> 0\n")
        }
        Position::Type => format!("let t{h} (x : {h}.{LEAF}) = x\n"),
    }
}

/// The byte range of a cell's whole written path `H.Leaf`, and of its `Leaf`,
/// in the probe file.
pub fn probe_spans(probe: &str, cell: &Cell) -> ((usize, usize), (usize, usize)) {
    let path = format!("{}.{LEAF}", cell.head);
    let line = probe_line(cell);
    let line_at = probe
        .rfind(&line)
        .expect("the probe file holds the cell's line");
    let start = line_at + line.find(&path).expect("the line writes the path");
    let end = start + path.len();
    ((start, end), (end - LEAF.len(), end))
}
