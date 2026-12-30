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
//!   only), internal or private.
//!
//! Beside the class chains, [`KindCell`]s put each other kind of type before
//! the dot: interfaces with no parent, one, two or a parent's parent, a class
//! or struct implementing an interface, a struct, an enum, an F# record,
//! union, exception and abbreviation, and generic types at an instantiation.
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
    /// A public static field `Tail : int` (C# only).
    Field,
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
}

impl Cell {
    /// The cell's key, which names its types.
    pub fn key(&self) -> String {
        let own = match self.own {
            Own::Method => "m",
            Own::Property => "p",
            Own::Field => "f",
        };
        let mut key = format!(
            "{}{}{own}_{}_{}",
            match self.lang {
                Lang::Cs => "C",
                Lang::Fs => "F",
            },
            self.depth,
            self.base.tag(),
            self.access.tag()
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

    /// The calls a probe writes of this cell, each the text after
    /// `<namespace>.D<key>.Tail`: an argument list for a method, nothing for
    /// a read of a property or field, and ` <- 1` for a write of a property
    /// whose accessors the cell varies.
    pub fn calls(&self) -> Vec<&'static str> {
        match self.own {
            Own::Property if self.accessors.is_some() => vec!["", WRITE],
            Own::Property | Own::Field => vec![""],
            Own::Method => {
                let mut out = vec![self.own_params.argument()];
                for other in [self.base, self.middle] {
                    if let BaseMember::StaticMethod(p) | BaseMember::InstanceMethod(p) = other
                        && !out.contains(&p.argument())
                    {
                        out.push(p.argument());
                    }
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
            Own::Field => unreachable!("F# cells plant no field"),
        };
        writeln!(out, "type {derived}() =\n    inherit {parent}()\n{own}").unwrap();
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
    }
    out
}

/// One probed call: the line it sits on in [`probe_source`]'s output, and
/// the span of its path, `<namespace>.D<key>.Tail`.
#[derive(Clone, Debug)]
pub struct Call {
    pub key: String,
    pub site: Site,
    /// The argument list written after the path, empty for a read.
    pub argument: &'static str,
    /// 1-based.
    pub line: u32,
    pub path_start: usize,
    pub path_end: usize,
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

/// The probe of every cell, from both sites, each call on a line of its own.
pub fn probe_source(cells: &[Cell]) -> (String, Vec<Call>) {
    let mut src = String::from("module Probe\n\n");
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
                    argument,
                    line,
                    path_start,
                    path_end,
                });
            }
            src.push('\n');
        }
    }
    for cell in kind_cells() {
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
                argument,
                line,
                path_start,
                path_end,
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
