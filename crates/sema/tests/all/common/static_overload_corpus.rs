//! The **static-overload** universe behind `static_overload_grid`: a type
//! whose own static `Tail` a type-qualified path names, beside something of
//! that name its base chain or an extension may add.
//!
//! Each cell is one derived type `D<key>` with a chain of its own (`B<key>`,
//! and at depth 2 an empty `M<key>` between them), so cells cannot see each
//! other. The dimensions:
//!
//! - the **language** the chain is written in ([`Lang`]): C# or F#;
//! - the **depth** of the base declaring the other member: 1 or 2;
//! - what the derived type **itself** declares ([`Own`]): a static method
//!   `Tail (int)`, a static property, or (C# only) a static field;
//! - what the base declares of the name ([`BaseMember`]): nothing, a static or
//!   instance method taking a `string`, an `int` (the derived method's own
//!   signature, which it hides), nothing (`unit`) or two arguments, a static or
//!   instance property, an instance property indexed by an `int` (and in F#
//!   a static one), or (C# only) a static or instance field;
//! - the base member's **accessibility** ([`Access`]): public, protected (C#
//!   only), internal or private;
//! - (with no base member) an F# static **extension** of the type's name
//!   ([`Ext`]): a method `Tail (string)` or a property, in an
//!   `[<AutoOpen>]` module of a namespace of its own under [`EXT_NS`] that
//!   the probe opens or does not,
//!   beside a derived static method, property or event (an F# type) or field
//!   (a C# one, which the F# fixture references).
//!
//! Beside the class chains, [`KindCell`]s put each other kind of type before
//! the dot: interfaces with no parent, one, two or a parent's parent, a class
//! or struct implementing an interface, a struct, an enum, an F# record,
//! union, exception and abbreviation, and generic types at an instantiation.
//! [`PlaceCell`]s put a static extension at each place F# looks for one, each
//! probed from a file of its own.
//!
//! Each cell is probed from two **sites** ([`Site`]): a top-level module,
//! and a class deriving from `D<key>`, where a protected member is
//! accessible. A method is called with an argument of its own parameter type
//! and, where the base's method takes another, with one of that type; a
//! property or field is read.

use std::fmt::Write as _;

/// The namespace each fixture's types live in.
pub const CS_NS: &str = "StaticOverload.Cs";
pub const FS_NS: &str = "StaticOverload.Fs";
/// The namespace of the F# fixture's extension modules.
pub const EXT_NS: &str = "StaticOverload.Ext";
/// The F# fixture's assembly name.
pub const FS_ASM: &str = "StaticOverloadFs";
/// The C# fixture's assembly name.
pub const CS_ASM: &str = "StaticOverloadCs";
/// The probed member's name.
pub const TAIL: &str = "Tail";
/// The text after a probed path that writes it.
pub const WRITE: &str = " <- 1";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Cs,
    Fs,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Own {
    /// `static Tail (int)`.
    Method,
    /// `static Tail : int`.
    Property,
    /// A public static field `Tail : int` (in F#, only beside an extension).
    Field,
    /// A public static event `Tail` (F# only, beside an extension).
    Event,
}

/// An F# static extension of the cell's type named `Tail`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ext {
    None,
    /// `static member Tail (arg : string)`, in a module the probe opens
    /// (`opened`) or does not.
    Method {
        opened: bool,
    },
    /// `static member Tail with get () = "ext"`, likewise.
    Property {
        opened: bool,
    },
}

impl Ext {
    fn tag(self) -> &'static str {
        match self {
            Ext::None => "",
            Ext::Method { opened: true } => "_xmo",
            Ext::Method { opened: false } => "_xmu",
            Ext::Property { opened: true } => "_xpo",
            Ext::Property { opened: false } => "_xpu",
        }
    }

    /// Whether the probe opens the extension's module.
    pub fn opened(self) -> bool {
        matches!(
            self,
            Ext::Method { opened: true } | Ext::Property { opened: true }
        )
    }
}

/// A method parameter list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Params {
    /// `(string)`: another signature than the derived method's.
    Str,
    /// `(int)`: the derived method's own signature.
    Int,
    /// `()`.
    Unit,
    /// `(int, string)`.
    Pair,
    /// `(float<m>)` (F# only).
    MeasureM,
    /// `(float<s>)` (F# only).
    MeasureS,
}

impl Params {
    const ALL: [Params; 4] = [Params::Str, Params::Int, Params::Unit, Params::Pair];

    fn tag(self) -> &'static str {
        match self {
            Params::Str => "s",
            Params::Int => "i",
            Params::Unit => "u",
            Params::Pair => "p",
            Params::MeasureM => "mm",
            Params::MeasureS => "ms",
        }
    }

    /// The argument a call of a method taking these writes.
    pub fn argument(self) -> &'static str {
        match self {
            Params::Str => "(\"abc\")",
            Params::Int => "(1)",
            Params::Unit => "()",
            Params::Pair => "(1, \"abc\")",
            Params::MeasureM => "(1.0<StaticOverload.Fs.m>)",
            Params::MeasureS => "(1.0<StaticOverload.Fs.s>)",
        }
    }

    fn cs(self) -> &'static str {
        match self {
            Params::Str => "string arg",
            Params::Int => "int arg",
            Params::Unit => "",
            Params::Pair => "int a, string b",
            Params::MeasureM | Params::MeasureS => unreachable!("C# has no units of measure"),
        }
    }

    fn fs(self) -> &'static str {
        match self {
            Params::Str => "(arg : string)",
            Params::Int => "(arg : int)",
            Params::Unit => "()",
            Params::Pair => "(a : int, b : string)",
            Params::MeasureM => "(arg : float<m>)",
            Params::MeasureS => "(arg : float<s>)",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BaseMember {
    None,
    StaticMethod(Params),
    InstanceMethod(Params),
    StaticProperty,
    InstanceProperty,
    /// An instance property indexed by an `int`: a C# indexer named
    /// `Tail` by `[IndexerName]`, or an F# indexed property.
    InstanceIndexed,
    /// A static property indexed by an `int` (F# only: C# has no static
    /// indexer).
    StaticIndexed,
    /// C# only.
    StaticField,
    /// C# only.
    InstanceField,
}

impl BaseMember {
    fn tag(self) -> String {
        match self {
            BaseMember::None => "n".into(),
            BaseMember::StaticMethod(p) => format!("sm{}", p.tag()),
            BaseMember::InstanceMethod(p) => format!("im{}", p.tag()),
            BaseMember::StaticProperty => "sp".into(),
            BaseMember::InstanceProperty => "ip".into(),
            BaseMember::InstanceIndexed => "ix".into(),
            BaseMember::StaticIndexed => "sx".into(),
            BaseMember::StaticField => "sf".into(),
            BaseMember::InstanceField => "if".into(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    Public,
    /// C# only: F# has no `protected`.
    Protected,
    Internal,
    Private,
}

impl Access {
    fn tag(self) -> &'static str {
        match self {
            Access::Public => "pub",
            Access::Protected => "pro",
            Access::Internal => "int",
            Access::Private => "pri",
        }
    }

    fn cs(self) -> &'static str {
        match self {
            Access::Public => "public",
            Access::Protected => "protected",
            Access::Internal => "internal",
            Access::Private => "private",
        }
    }

    fn fs(self) -> &'static str {
        match self {
            Access::Public => "",
            Access::Protected => unreachable!("F# has no protected"),
            Access::Internal => "internal ",
            Access::Private => "private ",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Site {
    /// A top-level module of the probe.
    Outside,
    /// A class of the probe deriving from the cell's type.
    Inside,
}

impl Site {
    pub const ALL: [Site; 2] = [Site::Outside, Site::Inside];

    pub fn tag(self) -> &'static str {
        match self {
            Site::Outside => "out",
            Site::Inside => "in",
        }
    }
}

/// The accessors a C# static property declares.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Accessors {
    Get,
    Set,
    GetSet,
}

impl Accessors {
    pub const ALL: [Accessors; 3] = [Accessors::Get, Accessors::Set, Accessors::GetSet];

    fn tag(self) -> &'static str {
        match self {
            Accessors::Get => "g",
            Accessors::Set => "s",
            Accessors::GetSet => "gs",
        }
    }

    /// A C# `public static new int Tail …` declaration with these accessors.
    fn cs(self) -> &'static str {
        match self {
            Accessors::Get => "{ get { return 1; } }",
            Accessors::Set => "{ set { } }",
            Accessors::GetSet => "{ get; set; }",
        }
    }
}

/// One planted chain.
#[derive(Clone, Debug)]
pub struct Cell {
    pub lang: Lang,
    pub depth: u8,
    pub own: Own,
    pub base: BaseMember,
    pub access: Access,
    /// What the level between the base and the type declares of the name
    /// (C#, at depth 2): [`BaseMember::None`] for nothing.
    pub middle: BaseMember,
    /// The type's own property's accessors and the base's static property's
    /// (C#), for the cells that read and write them; `None` elsewhere.
    pub accessors: Option<(Accessors, Accessors)>,
    /// The type's own method's parameter list.
    pub own_params: Params,
    pub ext: Ext,
}

impl Cell {
    /// The cell's key, which names its types.
    pub fn key(&self) -> String {
        let own = match self.own {
            Own::Method => "m",
            Own::Property => "p",
            Own::Field => "f",
            Own::Event => "e",
        };
        let mut key = format!(
            "{}{}{own}_{}_{}{}",
            match self.lang {
                Lang::Cs => "C",
                Lang::Fs => "F",
            },
            self.depth,
            self.base.tag(),
            self.access.tag(),
            self.ext.tag()
        );
        if self.middle != BaseMember::None {
            key.push_str(&format!("_m{}", self.middle.tag()));
        }
        if let Some((own, base)) = self.accessors {
            key.push_str(&format!("_a{}{}", own.tag(), base.tag()));
        }
        if self.own_params != Params::Int {
            key.push_str(&format!("_o{}", self.own_params.tag()));
        }
        key
    }

    pub fn derived(&self) -> String {
        format!("D{}", self.key())
    }

    pub fn base_name(&self) -> String {
        format!("B{}", self.key())
    }

    fn middle(&self) -> String {
        format!("M{}", self.key())
    }

    pub fn namespace(&self) -> &'static str {
        match self.lang {
            Lang::Cs => CS_NS,
            Lang::Fs => FS_NS,
        }
    }

    /// The namespace of this cell's extension module, its own: every cell's
    /// extension is named `Tail`, and the gate asks by name, so one opened
    /// beside another's would decide its call.
    pub fn extension_namespace(&self) -> String {
        format!("{EXT_NS}.{}", self.key())
    }

    /// The calls a probe writes of this cell, each the text after
    /// `<namespace>.D<key>.Tail`: an argument list for a method, nothing for
    /// a read of a property or field, and ` <- 1` for a write of a property
    /// whose accessors the cell varies.
    pub fn calls(&self) -> Vec<&'static str> {
        match self.own {
            Own::Property if self.accessors.is_some() => vec!["", WRITE],
            Own::Property | Own::Field | Own::Event => vec![""],
            Own::Method => {
                let mut out = vec![self.own_params.argument()];
                for other in [self.base, self.middle] {
                    if let BaseMember::StaticMethod(p) | BaseMember::InstanceMethod(p) = other
                        && !out.contains(&p.argument())
                    {
                        out.push(p.argument());
                    }
                }
                if matches!(self.ext, Ext::Method { .. }) {
                    out.push(Params::Str.argument());
                }
                out
            }
        }
    }

    fn cs_decls(&self, out: &mut String) {
        let base = self.base_name();
        let derived = self.derived();
        let access = self.access.cs();
        let member = match self.base {
            BaseMember::None => String::new(),
            BaseMember::StaticMethod(p) => {
                format!("    {access} static string Tail({}) => \"base\";\n", p.cs())
            }
            BaseMember::InstanceMethod(p) => {
                format!("    {access} string Tail({}) => \"base\";\n", p.cs())
            }
            BaseMember::StaticProperty => match self.accessors {
                Some((_, base)) => format!("    {access} static int Tail {}\n", base.cs()),
                None => format!("    {access} static string Tail => \"base\";\n"),
            },
            BaseMember::InstanceProperty => format!("    {access} string Tail => \"base\";\n"),
            BaseMember::InstanceIndexed => format!(
                "    [System.Runtime.CompilerServices.IndexerName(\"Tail\")]\n    {access} string this[int i] => \"base\";\n"
            ),
            BaseMember::StaticIndexed => unreachable!("C# has no static indexer"),
            BaseMember::StaticField => format!("    {access} static string Tail = \"base\";\n"),
            BaseMember::InstanceField => format!("    {access} string Tail = \"base\";\n"),
        };
        writeln!(out, "public class {base}\n{{\n{member}}}").unwrap();
        let parent = if self.depth == 2 {
            let middle = self.middle();
            let member = match self.middle {
                BaseMember::None => String::new(),
                BaseMember::StaticMethod(p) => {
                    format!(
                        "    public static new string Tail({}) => \"middle\";\n",
                        p.cs()
                    )
                }
                BaseMember::InstanceMethod(p) => {
                    format!("    public new string Tail({}) => \"middle\";\n", p.cs())
                }
                BaseMember::StaticProperty => {
                    "    public static new string Tail => \"middle\";\n".to_string()
                }
                BaseMember::InstanceProperty => {
                    "    public new string Tail => \"middle\";\n".to_string()
                }
                BaseMember::StaticField => {
                    "    public static new string Tail = \"middle\";\n".to_string()
                }
                BaseMember::InstanceField => {
                    "    public new string Tail = \"middle\";\n".to_string()
                }
                BaseMember::InstanceIndexed | BaseMember::StaticIndexed => {
                    unreachable!("no indexed middle member is planted")
                }
            };
            if member.is_empty() {
                writeln!(out, "public class {middle} : {base} {{ }}").unwrap();
            } else {
                writeln!(out, "public class {middle} : {base}\n{{\n{member}}}").unwrap();
            }
            middle
        } else {
            base
        };
        let own = match (self.own, self.accessors) {
            (Own::Method, _) => "    public static new int Tail(int arg) => arg;\n".to_string(),
            (Own::Property, Some((own, _))) => {
                format!("    public static new int Tail {}\n", own.cs())
            }
            (Own::Property, None) => "    public static new int Tail => 1;\n".to_string(),
            (Own::Field, _) => "    public static new int Tail = 1;\n".to_string(),
            (Own::Event, _) => unreachable!("C# cells plant no event"),
        };
        writeln!(out, "public class {derived} : {parent}\n{{\n{own}}}").unwrap();
    }

    fn fs_decls(&self, out: &mut String) {
        let base = self.base_name();
        let derived = self.derived();
        let access = self.access.fs();
        let member = match self.base {
            BaseMember::None => "    member _.Other = 0\n".to_string(),
            BaseMember::StaticMethod(p) => {
                format!("    static member {access}Tail {} = \"base\"\n", p.fs())
            }
            BaseMember::InstanceMethod(p) => {
                format!("    member {access}_.Tail {} = \"base\"\n", p.fs())
            }
            BaseMember::StaticProperty => format!("    static member {access}Tail = \"base\"\n"),
            BaseMember::InstanceProperty => format!("    member {access}_.Tail = \"base\"\n"),
            BaseMember::InstanceIndexed => {
                format!("    member {access}_.Tail with get (i : int) = \"base\"\n")
            }
            BaseMember::StaticIndexed => {
                format!("    static member {access}Tail with get (i : int) = \"base\"\n")
            }
            BaseMember::StaticField | BaseMember::InstanceField => {
                unreachable!("F# cells plant no field")
            }
        };
        writeln!(out, "type {base}() =\n{member}").unwrap();
        let parent = if self.depth == 2 {
            let middle = self.middle();
            writeln!(
                out,
                "type {middle}() =\n    inherit {base}()\n    member _.Middle = 0\n"
            )
            .unwrap();
            middle
        } else {
            base
        };
        let own = match self.own {
            Own::Method if self.own_params == Params::Int => {
                "    static member Tail (arg : int) = arg\n".to_string()
            }
            Own::Method => format!("    static member Tail {} = 0\n", self.own_params.fs()),
            Own::Property => "    static member Tail = 1\n".to_string(),
            Own::Field => unreachable!("F# declares no public static field"),
            Own::Event => {
                "    static let tail = Event<int>()\n    [<CLIEvent>]\n    static member Tail = tail.Publish\n"
                    .to_string()
            }
        };
        writeln!(out, "type {derived}() =\n    inherit {parent}()\n{own}").unwrap();
    }

    /// The `[<AutoOpen>]` module, in [`Self::extension_namespace`], that
    /// extends the cell's type.
    fn fs_extension(&self, out: &mut String) {
        let member = match self.ext {
            Ext::None => return,
            Ext::Method { .. } => "static member Tail (arg : string) = \"ext\"",
            Ext::Property { .. } => "static member Tail with get () = \"ext\"",
        };
        writeln!(
            out,
            "namespace {}\n\n[<AutoOpen>]\nmodule X{} =\n    type {}.{} with\n        {member}\n",
            self.extension_namespace(),
            self.key(),
            self.namespace(),
            self.derived()
        )
        .unwrap();
    }
}

/// Every cell.
pub fn corpus() -> Vec<Cell> {
    let mut out = Vec::new();
    for lang in [Lang::Cs, Lang::Fs] {
        let owns: &[Own] = match lang {
            Lang::Cs => &[Own::Method, Own::Property, Own::Field],
            Lang::Fs => &[Own::Method, Own::Property],
        };
        let mut bases = vec![BaseMember::None];
        for p in Params::ALL {
            bases.push(BaseMember::StaticMethod(p));
            bases.push(BaseMember::InstanceMethod(p));
        }
        bases.extend([
            BaseMember::StaticProperty,
            BaseMember::InstanceProperty,
            BaseMember::InstanceIndexed,
        ]);
        if lang == Lang::Fs {
            bases.push(BaseMember::StaticIndexed);
        }
        if lang == Lang::Cs {
            bases.extend([BaseMember::StaticField, BaseMember::InstanceField]);
        }
        let accesses: &[Access] = match lang {
            Lang::Cs => &[
                Access::Public,
                Access::Protected,
                Access::Internal,
                Access::Private,
            ],
            Lang::Fs => &[Access::Public, Access::Internal, Access::Private],
        };
        for depth in [1, 2] {
            for &own in owns {
                for &base in &bases {
                    let these: &[Access] = if base == BaseMember::None {
                        &[Access::Public]
                    } else {
                        accesses
                    };
                    for &access in these {
                        out.push(Cell {
                            lang,
                            depth,
                            own,
                            base,
                            access,
                            middle: BaseMember::None,
                            accessors: None,
                            own_params: Params::Int,
                            ext: Ext::None,
                        });
                    }
                }
            }
        }
    }
    let plain = |lang, depth, own, base| Cell {
        lang,
        depth,
        own,
        base,
        access: Access::Public,
        middle: BaseMember::None,
        accessors: None,
        own_params: Params::Int,
        ext: Ext::None,
    };
    // A level between that declares the name, of each kind, hiding the
    // base's method by signature or not: FCS merges methods only down to a
    // level that declares the name as another kind.
    for base in [
        BaseMember::StaticMethod(Params::Unit),
        BaseMember::StaticMethod(Params::Str),
    ] {
        for middle in [
            BaseMember::StaticMethod(Params::Unit),
            BaseMember::StaticMethod(Params::Str),
            BaseMember::StaticMethod(Params::Int),
            BaseMember::InstanceMethod(Params::Unit),
            BaseMember::StaticProperty,
            BaseMember::InstanceProperty,
            BaseMember::StaticField,
            BaseMember::InstanceField,
        ] {
            for own in [Own::Method, Own::Property, Own::Field] {
                out.push(Cell {
                    middle,
                    ..plain(Lang::Cs, 2, own, base)
                });
            }
        }
    }
    // Each combination of the type's own and its base's static property
    // accessors, read and written.
    for depth in [1, 2] {
        for own in Accessors::ALL {
            for base in Accessors::ALL {
                out.push(Cell {
                    accessors: Some((own, base)),
                    ..plain(Lang::Cs, depth, Own::Property, BaseMember::StaticProperty)
                });
            }
        }
    }
    // Signatures that differ only in a unit of measure, which IL erases.
    for depth in [1, 2] {
        for base in [Params::MeasureM, Params::MeasureS] {
            out.push(Cell {
                own_params: Params::MeasureS,
                ..plain(Lang::Fs, depth, Own::Method, BaseMember::StaticMethod(base))
            });
        }
    }
    // Beside an F# extension: the type directly on its base, which declares
    // nothing of the name, written in F# but for a field, which F# cannot
    // declare public and the F# fixture's extension reaches in the C# one.
    for own in [Own::Method, Own::Property, Own::Field, Own::Event] {
        for opened in [true, false] {
            for ext in [Ext::Method { opened }, Ext::Property { opened }] {
                let lang = if own == Own::Field {
                    Lang::Cs
                } else {
                    Lang::Fs
                };
                out.push(Cell {
                    ext,
                    ..plain(lang, 1, own, BaseMember::None)
                });
            }
        }
    }
    out
}

/// The C# fixture's source.
pub fn cs_source(cells: &[Cell]) -> String {
    let mut out = format!("namespace {CS_NS};\n\n");
    for cell in cells.iter().filter(|c| c.lang == Lang::Cs) {
        cell.cs_decls(&mut out);
    }
    for cell in kind_cells().iter().filter(|c| c.lang == Lang::Cs) {
        out.push_str(cell.decls);
        out.push('\n');
    }
    for cell in place_cells() {
        out.push_str(cell.cs_decls);
        out.push('\n');
    }
    for probe in fact_probes() {
        out.push_str(probe.cs_decls);
        out.push('\n');
    }
    out
}

/// The F# fixture's source.
pub fn fs_source(cells: &[Cell]) -> String {
    let mut out = format!("namespace {FS_NS}\n\n[<Measure>]\ntype m\n\n[<Measure>]\ntype s\n\n");
    for cell in cells.iter().filter(|c| c.lang == Lang::Fs) {
        cell.fs_decls(&mut out);
    }
    for cell in kind_cells().iter().filter(|c| c.lang == Lang::Fs) {
        out.push_str(cell.decls);
        out.push('\n');
    }
    for cell in cells {
        cell.fs_extension(&mut out);
    }
    for cell in place_cells() {
        out.push_str(cell.fs_decls);
    }
    for probe in fact_probes() {
        out.push_str(probe.fs_decls);
    }
    out
}

/// One probed call: the line it sits on in its probe's source, and the span
/// of its path, `<namespace>.D<key>.Tail`.
#[derive(Clone, Debug)]
pub struct Call {
    pub key: String,
    pub site: Site,
    /// The member the path ends in: [`TAIL`], or a [`PlaceCell`]'s own name.
    pub member: &'static str,
    /// The argument list written after the path, empty for a read.
    pub argument: &'static str,
    /// 1-based.
    pub line: u32,
    pub path_start: usize,
    pub path_end: usize,
    /// For a [`FactProbe`]'s type-qualified row, the C#-style extension
    /// container FCS must never bind the call to.
    pub never: Option<&'static str>,
}

impl Call {
    pub fn label(&self) -> String {
        let arg = match self.argument {
            "" => "read",
            WRITE => "write",
            argument => argument,
        };
        format!("{} {} {arg}", self.key, self.site.tag())
    }
}

/// The probes of the cells, from both sites, each call on a line of its
/// own: one of every cell whose extension the probe does not open, with the
/// kind cells, and one of each cell whose extension it opens, under `open`
/// of that cell's [`Cell::extension_namespace`] alone, so each call is probed
/// once and no other cell's extension is in scope at it.
pub fn probe_sources(cells: &[Cell]) -> Vec<(String, Vec<Call>)> {
    let unopened: Vec<&Cell> = cells.iter().filter(|c| !c.ext.opened()).collect();
    std::iter::once(probe_source(&unopened, None))
        .chain(
            cells
                .iter()
                .filter(|c| c.ext.opened())
                .map(|c| probe_source(&[c], Some(c.extension_namespace()))),
        )
        .collect()
}

/// A probe of `cells` under `open` of `opened`, with the kind cells where it
/// opens nothing.
fn probe_source(cells: &[&Cell], opened: Option<String>) -> (String, Vec<Call>) {
    let open_ext = opened.is_some();
    let mut src = String::from("module Probe\n\n");
    if let Some(namespace) = &opened {
        writeln!(src, "open {namespace}\n").unwrap();
    }
    let mut calls = Vec::new();
    let line_of = |src: &str| u32::try_from(src.matches('\n').count() + 1).unwrap();
    for cell in cells {
        let path = format!("{}.{}.{TAIL}", cell.namespace(), cell.derived());
        for site in Site::ALL {
            let indent = match site {
                Site::Outside => {
                    writeln!(src, "module Out{} =", cell.key()).unwrap();
                    "    "
                }
                Site::Inside => {
                    writeln!(
                        src,
                        "type In{}() =\n    inherit {}.{}()",
                        cell.key(),
                        cell.namespace(),
                        cell.derived()
                    )
                    .unwrap();
                    "        "
                }
            };
            for (i, argument) in cell.calls().into_iter().enumerate() {
                let head = match site {
                    Site::Outside => format!("{indent}let call{i} = "),
                    Site::Inside => format!("    static member Call{i} () =\n{indent}"),
                };
                src.push_str(&head);
                let line = line_of(&src);
                let path_start = src.len();
                src.push_str(&path);
                let path_end = src.len();
                writeln!(src, "{argument}").unwrap();
                calls.push(Call {
                    key: cell.key(),
                    site,
                    member: TAIL,
                    argument,
                    line,
                    path_start,
                    path_end,
                    never: None,
                });
            }
            src.push('\n');
        }
    }
    // The kind cells have no extensions of their own, so they are probed
    // once, in the file that opens none.
    for cell in kind_cells().into_iter().filter(|_| !open_ext) {
        writeln!(src, "module Out{} =", cell.key).unwrap();
        let path = format!("{}.{}.{TAIL}", cell.namespace(), cell.head);
        for (i, &argument) in cell.calls.iter().enumerate() {
            write!(src, "    let call{i} = ").unwrap();
            let line = line_of(&src);
            let path_start = src.len();
            src.push_str(&path);
            let path_end = src.len();
            writeln!(src, "{argument}").unwrap();
            calls.push(Call {
                key: cell.key.to_string(),
                site: Site::Outside,
                member: TAIL,
                argument,
                line,
                path_start,
                path_end,
                never: None,
            });
        }
        src.push('\n');
    }
    (src, calls)
}

/// A cell of another **kind of type** before the dot than a class with a
/// class chain: an interface (with parents or none), a class implementing
/// one, a struct, an enum, an F# record, union, exception and abbreviation,
/// and a generic type at an instantiation. Each is written out whole, with
/// type names of its own (`K<key>...`), and probed from a top-level module
/// only, as most of these cannot be inherited.
#[derive(Clone, Debug)]
pub struct KindCell {
    pub key: &'static str,
    pub lang: Lang,
    /// The declarations, in the fixture of [`Self::lang`].
    pub decls: &'static str,
    /// The type expression before `.Tail`, after the namespace.
    pub head: &'static str,
    /// The text after each `<namespace>.<head>.Tail`.
    pub calls: &'static [&'static str],
}

impl KindCell {
    pub fn namespace(&self) -> &'static str {
        match self.lang {
            Lang::Cs => CS_NS,
            Lang::Fs => FS_NS,
        }
    }
}

/// Every [`KindCell`].
pub fn kind_cells() -> Vec<KindCell> {
    let cs = |key, decls, head, calls| KindCell {
        key,
        lang: Lang::Cs,
        decls,
        head,
        calls,
    };
    let fs = |key, decls, head, calls| KindCell {
        key,
        lang: Lang::Fs,
        decls,
        head,
        calls,
    };
    const M: &[&str] = &["(1)", "(\"abc\")"];
    const R: &[&str] = &[""];
    vec![
        // Interfaces: no parent, one, two, a parent's parent, a parent with an
        // unrelated member; the interface's own static a method, a property
        // or a field.
        cs(
            "Ki0m",
            "public interface KIi0m { static int Tail(int a) => a; }\n",
            "KIi0m",
            M,
        ),
        cs(
            "Ki0p",
            "public interface KIi0p { static int Tail => 1; }\n",
            "KIi0p",
            R,
        ),
        cs(
            "Ki0f",
            "public interface KIi0f { static int Tail = 1; }\n",
            "KIi0f",
            R,
        ),
        cs(
            "Ki1m",
            "public interface KBi1m { static int Tail(string a) => 0; }\n\
             public interface KIi1m : KBi1m { static int Tail(int a) => a; }\n",
            "KIi1m",
            M,
        ),
        cs(
            "Ki1p",
            "public interface KBi1p { static int Tail(string a) => 0; }\n\
             public interface KIi1p : KBi1p { static int Tail => 1; }\n",
            "KIi1p",
            R,
        ),
        cs(
            "Ki1f",
            "public interface KBi1f { static int Tail(string a) => 0; }\n\
             public interface KIi1f : KBi1f { static int Tail = 1; }\n",
            "KIi1f",
            R,
        ),
        cs(
            "Ki1pp",
            "public interface KBi1pp { static int Tail => 2; }\n\
             public interface KIi1pp : KBi1pp { static int Tail => 1; }\n",
            "KIi1pp",
            R,
        ),
        cs(
            "Ki2m",
            "public interface KAi2m { static int Tail(string a) => 0; }\n\
             public interface KBi2m { static int Other() => 0; }\n\
             public interface KIi2m : KAi2m, KBi2m { static int Tail(int a) => a; }\n",
            "KIi2m",
            M,
        ),
        cs(
            "Ki2bm",
            "public interface KAi2bm { static int Other() => 0; }\n\
             public interface KBi2bm { static int Tail(string a) => 0; }\n\
             public interface KIi2bm : KAi2bm, KBi2bm { static int Tail(int a) => a; }\n",
            "KIi2bm",
            M,
        ),
        cs(
            "Kiggm",
            "public interface KGigm { static int Tail(string a) => 0; }\n\
             public interface KPigm : KGigm { }\n\
             public interface KIigm : KPigm { static int Tail(int a) => a; }\n",
            "KIigm",
            M,
        ),
        cs(
            "Kiggp",
            "public interface KGigp { static int Tail(string a) => 0; }\n\
             public interface KPigp : KGigp { }\n\
             public interface KIigp : KPigp { static int Tail => 1; }\n",
            "KIigp",
            R,
        ),
        cs(
            "Kiurm",
            "public interface KBiur { static int Other() => 0; }\n\
             public interface KIiur : KBiur { static int Tail(int a) => a; }\n",
            "KIiur",
            M,
        ),
        cs(
            "Kiurp",
            "public interface KBiurp { static int Other() => 0; }\n\
             public interface KIiurp : KBiurp { static int Tail => 1; }\n",
            "KIiurp",
            R,
        ),
        // A class implementing an interface that has a static of the name.
        cs(
            "Kcim",
            "public interface KBcim { static int Tail(string a) => 0; }\n\
             public class KDcim : KBcim { public static int Tail(int a) => a; }\n",
            "KDcim",
            M,
        ),
        cs(
            "Kcip",
            "public interface KBcip { static int Tail(string a) => 0; }\n\
             public class KDcip : KBcip { public static int Tail => 1; }\n",
            "KDcip",
            R,
        ),
        cs(
            "Kcif",
            "public interface KBcif { static int Tail(string a) => 0; }\n\
             public class KDcif : KBcif { public static int Tail = 1; }\n",
            "KDcif",
            R,
        ),
        cs(
            "Kcipp",
            "public interface KBcipp { static int Tail => 2; }\n\
             public class KDcipp : KBcipp { public static int Tail => 1; }\n",
            "KDcipp",
            R,
        ),
        // A struct (its bases `ValueType` and `Object`), and one implementing
        // an interface with a static of the name.
        cs(
            "Ksm",
            "public struct KSsm { public static int Tail(int a) => a; }\n",
            "KSsm",
            M,
        ),
        cs(
            "Ksp",
            "public struct KSsp { public static int Tail => 1; }\n",
            "KSsp",
            R,
        ),
        cs(
            "Ksim",
            "public interface KBsim { static int Tail(string a) => 0; }\n\
             public struct KSsim : KBsim { public static int Tail(int a) => a; }\n",
            "KSsim",
            M,
        ),
        // An enum's case, a static field (its bases `Enum`, `ValueType`,
        // `Object`).
        cs("Ken", "public enum KEen { Tail, Other }\n", "KEen", R),
        fs(
            "Kfen",
            "type KFEen =\n    | Tail = 0\n    | Other = 1\n\n",
            "KFEen",
            R,
        ),
        // F# records, unions and exceptions.
        fs(
            "Krm",
            "type KRrm =\n    { X : int }\n    static member Tail (a : int) = a\n\n",
            "KRrm",
            M,
        ),
        fs(
            "Krp",
            "type KRrp =\n    { X : int }\n    static member Tail = 1\n\n",
            "KRrp",
            R,
        ),
        fs(
            "Kum",
            "type KUum =\n    | A\n    | B of int\n    static member Tail (a : int) = a\n\n",
            "KUum",
            M,
        ),
        fs(
            "Kup",
            "type KUup =\n    | A\n    | B of int\n    static member Tail = 1\n\n",
            "KUup",
            R,
        ),
        fs(
            "Kxm",
            "exception KXxm of int\n    with\n        static member Tail (a : int) = a\n\n",
            "KXxm",
            M,
        ),
        // Abbreviations of a class whose base has nothing of the name, and of
        // one whose base has a static method of it.
        fs(
            "Kam",
            "type KTam() =\n    static member Tail (a : int) = a\n\ntype KAam = KTam\n\n",
            "KAam",
            M,
        ),
        fs(
            "Kabm",
            "type KBabm() =\n    static member Tail (a : string) = 0\n\n\
             type KTabm() =\n    inherit KBabm()\n    static member Tail (a : int) = a\n\n\
             type KAabm = KTabm\n\n",
            "KAabm",
            M,
        ),
        // Generic types at an instantiation: alone, on a generic base with a
        // static of the name, and on a non-generic base with one.
        cs(
            "Kgm",
            "public class KGgm<T> { public static int Tail(int a) => a; }\n",
            "KGgm<int>",
            M,
        ),
        cs(
            "Kggm",
            "public class KBggm<T> { public static int Tail(string a) => 0; }\n\
             public class KGggm<T> : KBggm<T> { public static int Tail(int a) => a; }\n",
            "KGggm<int>",
            M,
        ),
        cs(
            "Kgim",
            "public class KBgim<T> { public static int Tail(string a) => 0; }\n\
             public class KGgim : KBgim<int> { public static int Tail(int a) => a; }\n",
            "KGgim",
            M,
        ),
        cs(
            "Kgnm",
            "public class KBgnm { public static int Tail(string a) => 0; }\n\
             public class KGgnm<T> : KBgnm { public static int Tail(int a) => a; }\n",
            "KGgnm<int>",
            M,
        ),
        fs(
            "Kfgm",
            "type KFGgm<'T>() =\n    static member Tail (a : int) = a\n\n",
            "KFGgm<int>",
            M,
        ),
    ]
}

/// A cell for one **place F# looks for a static extension** of a type's own
/// static `Tail (int)`: a C# type `P<key>` in [`CS_NS`], an extension
/// `Tail (string)` declared at the place, and a probe file of its own whose
/// header reaches that place, or deliberately does not. The places: a module
/// the probe opens by name, a module it does not open in a namespace it
/// opens, an `[<AutoOpen>]` module of the namespace enclosing the probe, a
/// module an assembly-level `[<AutoOpen>]` names, a C#-style extension
/// method (instance-shaped, which a type-qualified call never reaches), a
/// C# 14 static extension block, and an augmentation in the probe file
/// itself, in scope and out of it. An augmentation in an earlier project
/// file is `augmentation_head_grid`'s.
#[derive(Clone, Debug)]
pub struct PlaceCell {
    pub key: &'static str,
    /// The member's name, the cell's own: the gate asks by name, whatever
    /// type an extension extends, so a name two cells shared would let one
    /// cell's extension decide the other's call.
    pub member: &'static str,
    /// The C# type and, for a C# extension, its container, in [`CS_NS`].
    pub cs_decls: &'static str,
    /// The F# fixture's declarations, each starting a `namespace` of its own.
    pub fs_decls: &'static str,
    /// The probe file's text before its calls: its header and `open`s, and
    /// any declaration of its own.
    pub header: &'static str,
}

impl PlaceCell {
    /// The probe of this cell: `header`, then a module calling
    /// `StaticOverload.Cs.P<key>.<member>` with `(1)` and `("abc")`.
    pub fn probe_source(&self) -> (String, Vec<Call>) {
        let mut src = self.header.to_string();
        let mut calls = Vec::new();
        writeln!(src, "module Out{} =", self.key).unwrap();
        let path = format!("{CS_NS}.P{}.{}", self.key, self.member);
        for (i, argument) in ["(1)", "(\"abc\")"].into_iter().enumerate() {
            write!(src, "    let call{i} = ").unwrap();
            let line = u32::try_from(src.matches('\n').count() + 1).unwrap();
            let path_start = src.len();
            src.push_str(&path);
            let path_end = src.len();
            writeln!(src, "{argument}").unwrap();
            calls.push(Call {
                key: self.key.to_string(),
                site: Site::Outside,
                member: self.member,
                argument,
                line,
                path_start,
                path_end,
                never: None,
            });
        }
        (src, calls)
    }
}

/// Every [`PlaceCell`].
pub fn place_cells() -> Vec<PlaceCell> {
    let cell = |key, member, cs_decls, fs_decls, header| PlaceCell {
        key,
        member,
        cs_decls,
        fs_decls,
        header,
    };
    vec![
        // A module the probe opens by name.
        cell(
            "mod",
            "ModTail",
            "public class Pmod { public static int ModTail(int a) => a; }\n",
            "namespace StaticOverload.Place\n\n\
             module XPmod =\n    type StaticOverload.Cs.Pmod with\n        \
             static member ModTail (arg : string) = \"ext\"\n\n",
            "module ProbePmod\n\nopen StaticOverload.Place.XPmod\n\n",
        ),
        // The same shape, its module not opened, in a namespace the probe
        // opens.
        cell(
            "modu",
            "ModuTail",
            "public class Pmodu { public static int ModuTail(int a) => a; }\n",
            "namespace StaticOverload.Place\n\n\
             module XPmodu =\n    type StaticOverload.Cs.Pmodu with\n        \
             static member ModuTail (arg : string) = \"ext\"\n\n",
            "module ProbePmodu\n\nopen StaticOverload.Place\n\n",
        ),
        // An `[<AutoOpen>]` module of the namespace enclosing the probe.
        cell(
            "ns",
            "NsTail",
            "public class Pns { public static int NsTail(int a) => a; }\n",
            "namespace StaticOverload.PlaceNs\n\n\
             [<AutoOpen>]\nmodule XPns =\n    type StaticOverload.Cs.Pns with\n        \
             static member NsTail (arg : string) = \"ext\"\n\n",
            "module StaticOverload.PlaceNs.ProbePns\n\n",
        ),
        // A module an assembly-level `[<AutoOpen>]` names, in scope in every
        // probe.
        cell(
            "asm",
            "Tip",
            "public class Pasm { public static int Tip(int a) => a; }\n",
            "namespace StaticOverload.PlaceAsm\n\n\
             module XPasm =\n    type StaticOverload.Cs.Pasm with\n        \
             static member Tip (arg : string) = \"ext\"\n\n\
             module AsmAutoOpen =\n    \
             [<assembly: AutoOpen(\"StaticOverload.PlaceAsm.XPasm\")>]\n    do ()\n\n",
            "module ProbePasm\n\n",
        ),
        // A C#-style extension method of the name, in a namespace the probe
        // opens.
        cell(
            "cs",
            "CsTail",
            "public class Pcs { public static int CsTail(int a) => a; }\n\
             public static class PcsExt { public static int CsTail(this Pcs p, string a) => 0; }\n",
            "",
            "module ProbePcs\n\nopen StaticOverload.Cs\n\n",
        ),
        // A C# 14 static extension block, in a namespace the probe opens.
        cell(
            "cs14",
            "Cs14Tail",
            "public class Pcs14 { public static int Cs14Tail(int a) => a; }\n\
             public static class Pcs14Ext { extension(Pcs14) { public static int Cs14Tail(string a) => 0; } }\n",
            "",
            "module ProbePcs14\n\nopen StaticOverload.Cs\n\n",
        ),
        // An augmentation in the probe file, in scope at the calls.
        cell(
            "own",
            "OwnTail",
            "public class Pown { public static int OwnTail(int a) => a; }\n",
            "",
            "module ProbePown\n\n\
             [<AutoOpen>]\nmodule XPown =\n    type StaticOverload.Cs.Pown with\n        \
             static member OwnTail (arg : string) = \"ext\"\n\n",
        ),
        // Containers whose path, `Module` suffixes and generic arities
        // dropped, is the owner's: each is another entity, and its extension
        // counts. `cm`: a module named `<type>Module`.
        cell(
            "cm",
            "CmTail",
            "public class Pcm { public static int CmTail(int a) => a; }\n",
            "namespace StaticOverload.Cs\n\n\
             [<AutoOpen>]\nmodule PcmModule =\n    type StaticOverload.Cs.Pcm with\n        \
             static member CmTail (arg : string) = \"ext\"\n\n",
            "module ProbePcm\n\nopen StaticOverload.Cs\n\n",
        ),
        // A module of the type's own name, `ModuleSuffix` written: it compiles
        // to `PmswModule`, in another assembly than the type.
        cell(
            "msw",
            "MswTail",
            "public class Pmsw { public static int MswTail(int a) => a; }\n",
            "namespace StaticOverload.Cs\n\n\
             [<AutoOpen>]\n\
             [<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]\n\
             module Pmsw =\n    type StaticOverload.Cs.Pmsw with\n        \
             static member MswTail (arg : string) = \"ext\"\n\n",
            "module ProbePmsw\n\nopen StaticOverload.Cs\n\n",
        ),
        // A module beside an F# type of its name, `ModuleSuffix` implied: the
        // same assembly as the type.
        cell(
            "msi",
            "MsiTail",
            "",
            "namespace StaticOverload.Cs\n\n\
             type Pmsi() =\n    static member MsiTail (a : int) = a\n\n\
             [<AutoOpen>]\nmodule Pmsi =\n    type Pmsi with\n        \
             static member MsiTail (arg : string) = \"ext\"\n\n",
            "module ProbePmsi\n\nopen StaticOverload.Cs\n\n",
        ),
        // A module of the type's full name, unsuffixed, in another assembly.
        cell(
            "dup",
            "DupTail",
            "public class Pdup { public static int DupTail(int a) => a; }\n",
            "namespace StaticOverload.Cs\n\n\
             [<AutoOpen>]\nmodule Pdup =\n    type StaticOverload.Cs.Pdup with\n        \
             static member DupTail (arg : string) = \"ext\"\n\n",
            "module ProbePdup\n\nopen StaticOverload.Cs\n\n",
        ),
        // A generic type of the owner's name holding a C#-style extension of
        // it, which a type-qualified call never reaches.
        cell(
            "gen",
            "GenTail",
            "public class Pgen { public static int GenTail(int a) => a; }\n",
            "namespace StaticOverload.Cs\n\n\
             [<System.Runtime.CompilerServices.Extension>]\n\
             type Pgen<'T> =\n    [<System.Runtime.CompilerServices.Extension>]\n    \
             static member GenTail (p : StaticOverload.Cs.Pgen, arg : string) = \"ext\"\n\n",
            "module ProbePgen\n\nopen StaticOverload.Cs\n\n",
        ),
        // A module whose name differs from the type's only in case.
        cell(
            "case",
            "CaseTail",
            "public class Pcase { public static int CaseTail(int a) => a; }\n",
            "namespace StaticOverload.Cs\n\n\
             [<AutoOpen>]\nmodule PCASE =\n    type StaticOverload.Cs.Pcase with\n        \
             static member CaseTail (arg : string) = \"ext\"\n\n",
            "module ProbePcase\n\nopen StaticOverload.Cs\n\n",
        ),
        // The owner's one `SelfTail` is its own C#-style extension method, of
        // `int`, which a call on the type reaches as a plain static: one of
        // its own members, not counted against it though its namespace is
        // open.
        cell(
            "self",
            "SelfTail",
            "public static class Pself { public static int SelfTail(this int a) => a; }\n",
            "",
            "module ProbePself\n\nopen StaticOverload.Cs\n\n",
        ),
        // The same in F#: the owner's one `FseTail` is its own `[<Extension>]`
        // static, which the pickle declares as a member of the type, not as
        // an optional extension.
        cell(
            "fse",
            "FseTail",
            "",
            "namespace StaticOverload.Cs\n\n\
             [<System.Runtime.CompilerServices.Extension>]\n\
             type Pfse =\n    [<System.Runtime.CompilerServices.Extension>]\n    \
             static member FseTail (a : int) = a\n\n",
            "module ProbePfse\n\nopen StaticOverload.Cs\n\n",
        ),
        // An augmentation in the probe file, in a module the calls cannot see.
        cell(
            "ownu",
            "OwnuTail",
            "public class Pownu { public static int OwnuTail(int a) => a; }\n",
            "",
            "module ProbePownu\n\n\
             module XPownu =\n    type StaticOverload.Cs.Pownu with\n        \
             static member OwnuTail (arg : string) = \"ext\"\n\n",
        ),
    ]
}

/// One row of a [`FactProbe`]: `path` written with `argument` after it (a
/// read where it is empty).
#[derive(Clone, Copy, Debug)]
pub struct FactRow {
    pub path: &'static str,
    /// The member `path` ends in.
    pub member: &'static str,
    pub argument: &'static str,
    /// For a call qualified by a type that is not the extension's container,
    /// the container FCS must never bind it to.
    pub never: Option<&'static str>,
}

/// A **C#-style extension** against a type-qualified call, at one place F#
/// might look for it: written in C#, in F#, as a C# 14 extension block, in
/// the probe file itself, and brought by `open type`. Each type-qualified
/// row names the extension's container in [`FactRow::never`], and
/// `static_overload_grid` asserts FCS binds no such row to it: the fact
/// behind reading a C#-style extension as reachable from an instance alone.
/// The instance call and the call through the container, which do reach it,
/// stand beside them, and so does a type whose own static is its extension
/// (`Fself`), where FCS binds the type's static.
///
/// Two more probe an F# optional extension whose `open` comes after the call
/// (#2223): in a `module rec`, where FCS applies the `open` to the whole group
/// and binds the extension (reporting FS3200), and in a plain module, where
/// it binds the type's own static.
#[derive(Clone, Debug)]
pub struct FactProbe {
    pub key: &'static str,
    /// The C# fixture's declarations, in [`CS_NS`].
    pub cs_decls: &'static str,
    /// The F# fixture's declarations, each starting a `namespace` of its own.
    pub fs_decls: &'static str,
    /// The probe file's text before its rows.
    pub header: &'static str,
    pub rows: Vec<FactRow>,
    /// The probe file's text after its rows.
    pub trailer: &'static str,
}

impl FactProbe {
    /// The probe: `header`, then a top-level `let` per row.
    pub fn probe_source(&self) -> (String, Vec<Call>) {
        let mut src = self.header.to_string();
        let mut calls = Vec::new();
        for (i, row) in self.rows.iter().enumerate() {
            write!(src, "let fact{i} = ").unwrap();
            let line = u32::try_from(src.matches('\n').count() + 1).unwrap();
            let path_start = src.len();
            src.push_str(row.path);
            let path_end = src.len();
            if !row.argument.is_empty() {
                src.push(' ');
            }
            writeln!(src, "{}", row.argument).unwrap();
            calls.push(Call {
                key: format!("fact-{}:{}", self.key, row.path),
                site: Site::Outside,
                member: row.member,
                argument: row.argument,
                line,
                path_start,
                path_end,
                never: row.never,
            });
        }
        src.push_str(self.trailer);
        (src, calls)
    }
}

/// Every [`FactProbe`].
pub fn fact_probes() -> Vec<FactProbe> {
    let row = |path, member, argument, never| FactRow {
        path,
        member,
        argument,
        never,
    };
    vec![
        // Written in C#, and as a C# 14 extension block.
        FactProbe {
            key: "cs",
            cs_decls: "public class Fc { public static int FcOwn(int a) => a; \
                       public static int FcShared(int a) => a; }\n\
                       public static class FcExt {\n\
                       public static int FcTail(this Fc c, string s) => 0;\n\
                       public static int FcShared(this Fc c, string s) => 0;\n\
                       public static int FcGen<T>(this Fc c, T x) => 0;\n\
                       public static int FcProp(this Fc c) => 0;\n}\n\
                       public class Fc14 { public static int Fc14Own(int a) => a; }\n\
                       public static class Fc14Ext {\n\
                       extension(Fc14 c) { public int Fc14IProp => 0; \
                       public int Fc14IMeth(string s) => 0; }\n\
                       extension(Fc14) { public static int Fc14SProp => 0; \
                       public static int Fc14SMeth(string s) => 0; \
                       public static int Fc14Own(string s) => 0; }\n}\n",
            fs_decls: "",
            header: "module ProbeFactCs\n\nopen StaticOverload.Cs\n\n\
                     let fc = Fc()\nlet fc14 = Fc14()\n\n",
            rows: vec![
                row("Fc.FcTail", "FcTail", "(\"abc\")", Some("FcExt")),
                row("Fc.FcTail", "FcTail", "(fc, \"abc\")", Some("FcExt")),
                row("Fc.FcTail", "FcTail", "", Some("FcExt")),
                row("Fc.FcGen", "FcGen", "(1)", Some("FcExt")),
                row("Fc.FcProp", "FcProp", "", Some("FcExt")),
                row("Fc.FcProp", "FcProp", "()", Some("FcExt")),
                row("Fc.FcShared", "FcShared", "(\"abc\")", Some("FcExt")),
                row("Fc.FcShared", "FcShared", "(fc, \"abc\")", Some("FcExt")),
                row("fc.FcTail", "FcTail", "(\"abc\")", None),
                row("FcExt.FcTail", "FcTail", "(fc, \"abc\")", None),
                row("Fc14.Fc14SProp", "Fc14SProp", "", Some("Fc14Ext")),
                row("Fc14.Fc14SMeth", "Fc14SMeth", "(\"x\")", Some("Fc14Ext")),
                row("Fc14.Fc14Own", "Fc14Own", "(\"x\")", Some("Fc14Ext")),
                row("Fc14.Fc14IMeth", "Fc14IMeth", "(\"x\")", Some("Fc14Ext")),
                row("fc14.Fc14IMeth", "Fc14IMeth", "(\"x\")", None),
                row("fc14.Fc14IProp", "Fc14IProp", "", None),
            ],
            trailer: "",
        },
        // Written in F#: of an F# type, of the C# fixture's `Fc`, and of a
        // type that is its own container.
        FactProbe {
            key: "fs",
            cs_decls: "",
            fs_decls: "namespace StaticOverload.FactsFs\n\n\
                       open System.Runtime.CompilerServices\n\n\
                       type Ff() =\n    static member FfOwn (a : int) = a\n    \
                       static member FfShared (a : int) = a\n\n\
                       [<Extension>]\ntype FfExt =\n    \
                       [<Extension>]\n    static member FfTail (c : Ff, s : string) = 0\n    \
                       [<Extension>]\n    static member FfShared (c : Ff, s : string) = 0\n    \
                       [<Extension>]\n    static member FfGen<'T> (c : Ff, x : 'T) = 0\n    \
                       [<Extension>]\n    static member FfProp (c : Ff) = 0\n    \
                       [<Extension>]\n    \
                       static member FfOnCs (c : StaticOverload.Cs.Fc, s : string) = 0\n\n\
                       [<Extension>]\ntype Fself() =\n    \
                       [<Extension>]\n    static member FselfTail (a : Fself, s : string) = 0\n\n",
            header: "module ProbeFactFs\n\nopen StaticOverload.FactsFs\n\n\
                     let ff = Ff()\nlet fself = Fself()\nlet fc = StaticOverload.Cs.Fc()\n\n",
            rows: vec![
                row("Ff.FfTail", "FfTail", "(\"abc\")", Some("FfExt")),
                row("Ff.FfTail", "FfTail", "(ff, \"abc\")", Some("FfExt")),
                row("Ff.FfTail", "FfTail", "", Some("FfExt")),
                row("Ff.FfGen", "FfGen", "(1)", Some("FfExt")),
                row("Ff.FfProp", "FfProp", "", Some("FfExt")),
                row("Ff.FfProp", "FfProp", "()", Some("FfExt")),
                row("Ff.FfShared", "FfShared", "(\"abc\")", Some("FfExt")),
                row("Ff.FfShared", "FfShared", "(ff, \"abc\")", Some("FfExt")),
                row("ff.FfTail", "FfTail", "(\"abc\")", None),
                row("FfExt.FfTail", "FfTail", "(ff, \"abc\")", None),
                row(
                    "StaticOverload.Cs.Fc.FfOnCs",
                    "FfOnCs",
                    "(\"abc\")",
                    Some("FfExt"),
                ),
                row(
                    "StaticOverload.Cs.Fc.FfOnCs",
                    "FfOnCs",
                    "(fc, \"abc\")",
                    Some("FfExt"),
                ),
                row("Fself.FselfTail", "FselfTail", "(fself, \"abc\")", None),
                row("Fself.FselfTail", "FselfTail", "(\"abc\")", None),
                row("fself.FselfTail", "FselfTail", "(\"abc\")", None),
            ],
            trailer: "",
        },
        // In the probe file, beside the type and in an `[<AutoOpen>]` module.
        FactProbe {
            key: "same",
            cs_decls: "",
            fs_decls: "",
            header: "module ProbeFactSame\n\n\
                     open System.Runtime.CompilerServices\n\n\
                     type Sf() =\n    static member SfOwn (a : int) = a\n\n\
                     [<Extension>]\ntype SfExt =\n    \
                     [<Extension>]\n    static member SfTail (c : Sf, s : string) = 0\n    \
                     [<Extension>]\n    static member SfOwn (c : Sf, s : string) = 0\n\n\
                     [<AutoOpen>]\nmodule SfInner =\n    \
                     [<Extension>]\n    type SfInnerExt =\n        \
                     [<Extension>]\n        static member SfITail (c : Sf, s : string) = 0\n\n\
                     let sf = Sf()\n\n",
            rows: vec![
                row("Sf.SfTail", "SfTail", "(\"abc\")", Some("SfExt")),
                row("Sf.SfOwn", "SfOwn", "(\"abc\")", Some("SfExt")),
                row("Sf.SfITail", "SfITail", "(\"abc\")", Some("SfInnerExt")),
                row("sf.SfTail", "SfTail", "(\"abc\")", None),
            ],
            trailer: "",
        },
        // Brought by `open type` of its container.
        FactProbe {
            key: "opentype",
            cs_decls: "",
            fs_decls: "",
            header: "module ProbeFactOpenType\n\n\
                     open System.Runtime.CompilerServices\n\n\
                     type Sg() =\n    static member SgOwn (a : int) = a\n\n\
                     [<Extension>]\ntype SgExt =\n    \
                     [<Extension>]\n    static member SgTail (c : Sg, s : string) = 0\n\n\
                     open type SgExt\n\n\
                     let sg = Sg()\n\n",
            rows: vec![
                row("Sg.SgTail", "SgTail", "(\"x\")", Some("SgExt")),
                row("SgTail", "SgTail", "(sg, \"x\")", None),
                row("sg.SgTail", "SgTail", "(\"x\")", None),
            ],
            trailer: "",
        },
        // An F# extension whose `open` follows the call, in a `module rec`.
        FactProbe {
            key: "rec",
            cs_decls: "public class Frec { public static int RecTail(int a) => a; }\n",
            fs_decls: "namespace StaticOverload.FactsRec\n\n\
                       module XFrec =\n    type StaticOverload.Cs.Frec with\n        \
                       static member RecTail (arg : string) = \"ext\"\n\n",
            header: "module rec ProbeFactRec\n\n",
            rows: vec![
                row(
                    "StaticOverload.Cs.Frec.RecTail",
                    "RecTail",
                    "(\"abc\")",
                    None,
                ),
                row("StaticOverload.Cs.Frec.RecTail", "RecTail", "(1)", None),
            ],
            trailer: "\nopen StaticOverload.FactsRec.XFrec\n",
        },
        // The same, in a module that is not `rec`.
        FactProbe {
            key: "late",
            cs_decls: "public class Flate { public static int LateTail(int a) => a; }\n",
            fs_decls: "namespace StaticOverload.FactsLate\n\n\
                       module XFlate =\n    type StaticOverload.Cs.Flate with\n        \
                       static member LateTail (arg : string) = \"ext\"\n\n",
            header: "module ProbeFactLate\n\n",
            rows: vec![
                row(
                    "StaticOverload.Cs.Flate.LateTail",
                    "LateTail",
                    "(\"abc\")",
                    None,
                ),
                row("StaticOverload.Cs.Flate.LateTail", "LateTail", "(1)", None),
            ],
            trailer: "\nopen StaticOverload.FactsLate.XFlate\n",
        },
    ]
}
