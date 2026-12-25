//! The **companion corpus**: the F# source for the `SemaCompanionFixture`
//! assembly `companion_head_diff` probes, generated from the dimension enums so
//! the F# universe and the Rust side's matrix cannot drift apart (the
//! `tier_corpus` pattern).
//!
//! One `(namespace, simple name)` in a referenced assembly can hold **several**
//! entities at once: a type and its companion module (`type TypeInfo<'a,'b>`
//! beside `[<RequireQualifiedAccess>] module TypeInfo`, which the compiler emits
//! as `TypeInfoModule` but F# source still spells `TypeInfo`), and types at
//! several generic arities. A dotted path's *head* therefore does not name a
//! candidate — it names a **candidate set** — and which member of that set FCS
//! binds depends on where the *tail* lives. That question is orthogonal to the
//! tier ladder [`tier_corpus`](super::tier_corpus) measures: the ladder says
//! which namespace wins, this corpus says which of a namespace's same-named
//! entities does.
//!
//! It is a real wrong answer, not a hypothetical: on `WoofWare.PawPrint`'s main
//! library `TypeInfo.NominallyEqual` (a static member of the record) and
//! `MethodBody.Il` (a case of the union) bound `System.Reflection.TypeInfo` /
//! `System.Reflection.MethodBody` from an `open System.Reflection`, because the
//! reading in the file's *own* namespace picked the companion module out of the
//! candidate set, found no such member on it, and ceded the path to the
//! higher-priority open's partial reading.
//!
//! ## The dimensions
//!
//! - [`Holder`] — which entities the plant's namespace declares under the name.
//! - [`Arity`] — the type's declared generic arity. The probe **always** writes
//!   the name bare, so a generic plant is reached at an arity nothing declares;
//!   FCS infers it (`FS1125`) rather than failing, and an arity-keyed lookup
//!   that filters instead of preferring never finds the type at all.
//! - [`Tail`] — which of the two candidates declares the probed leaf. `Both`
//!   is the tie-break cell (fsi-measured: at an unqualified head the **module**
//!   wins; through a written qualifier or below the head the type does), `Neither` the
//!   cell that must not commit anything.
//! - [`TypeShape`] — what the *type* contributes the leaf as: a static method, a
//!   static property, a union case with a field, or a nullary union case. Each
//!   compiles to different metadata (a method; a property; a `New…` factory plus
//!   a nested carrier; a static property), and a lookup keyed on one surface is
//!   blind to the others. A fifth shape, a constructible class, exists for the
//!   terminal position, which has no leaf to contribute.
//! - [`Position`] — expression, pattern, **terminal**, or **qualified**
//!   expression, or a pair below the head: under the namespace or under a
//!   module, in expression or type position. A pattern head is a lookup in F#'s *constructor* namespace,
//!   where a module value cannot compete at all; a terminal head asks for no
//!   leaf, so every candidate trivially supplies the path and only the candidate
//!   order decides — which is why a module must not own one (FCS wants a value
//!   there, and a module is not one); a qualified head is reached through a
//!   written namespace, where FCS searches types before modules.
//! - [`Suffix`] — whether a pair's module writes `ModuleSuffix` or has it
//!   implied by the type beside it.
//! - `decoy` — whether an explicitly `open`ed namespace declares a same-named
//!   type that does **not** hold the leaf. This is the tier interaction the
//!   PawPrint sites hit: the decoy outranks the plant, so only a tail-sensitive
//!   walk reaches the plant.
//! - [`Hazard`] — a second supplier of the leaf on the *type's* side that the
//!   type's own members do not show: a static extension member from an
//!   `[<AutoOpen>]` module, or a static method inherited from a base class.
//!   Each takes a `string` where the type's own `Tail` takes an `int`, and the
//!   probe applies the path to `"abc"`, so FCS's overload resolution, not the
//!   member table, decides which declaration the leaf names.
//!
//! Beside the plants, [`CarrierCell`]s pose a question no single namespace
//! can: one path written through two `open`ed namespaces, the later of which
//! reaches a **union** on the way down, whose field-carrying case fsc
//! compiles to a nested class of the case's name. That class is not an F#
//! type; FCS skips it and takes the earlier namespace's real type.

/// What the plant's namespace declares under the plant's simple name.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Holder {
    /// A type alone.
    TypeOnly,
    /// A module alone.
    ModuleOnly,
    /// A type **and** its companion module — the shape whose candidate set has
    /// two members at one name.
    Both,
}

impl Holder {
    pub const ALL: [Holder; 3] = [Holder::TypeOnly, Holder::ModuleOnly, Holder::Both];

    fn tag(self) -> &'static str {
        match self {
            Holder::TypeOnly => "T",
            Holder::ModuleOnly => "M",
            Holder::Both => "B",
        }
    }

    fn has_type(self) -> bool {
        matches!(self, Holder::TypeOnly | Holder::Both)
    }

    fn has_module(self) -> bool {
        matches!(self, Holder::ModuleOnly | Holder::Both)
    }
}

/// The type's declared generic arity. The module is always non-generic, and the
/// probe always writes the head bare.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Arity {
    /// Non-generic: the written (bare) arity is the declared one.
    Mono,
    /// One type parameter, so **nothing** at the name holds the written arity.
    Generic,
}

impl Arity {
    pub const ALL: [Arity; 2] = [Arity::Mono, Arity::Generic];

    /// How many type parameters the plant's type declares — the number FCS
    /// writes into a rendered `Foo<…>` marker, and the number a consumer of
    /// that rendering must be able to recover.
    pub fn count(self) -> usize {
        match self {
            Arity::Mono => 0,
            Arity::Generic => 1,
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Arity::Mono => "0",
            Arity::Generic => "1",
        }
    }

    fn params(self) -> &'static str {
        match self {
            Arity::Mono => "",
            Arity::Generic => "<'T>",
        }
    }

    /// The type a field of the plant's type carries — the type parameter when
    /// there is one, so a generic plant does not declare an unused parameter.
    fn payload(self) -> &'static str {
        match self {
            Arity::Mono => "int",
            Arity::Generic => "'T",
        }
    }
}

/// How the companion module of a [`Holder::Both`] pair gets its compiled
/// `…Module` name.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Suffix {
    /// `[<CompilationRepresentation(ModuleSuffix)>]` written on the module.
    Explicit,
    /// Nothing written: the same-named type beside the module implies it.
    Implied,
}

impl Suffix {
    pub const ALL: [Suffix; 2] = [Suffix::Explicit, Suffix::Implied];

    /// The suffix a pair of `arity` has when the cell's name carries no
    /// suffix tag, so that the cells that predate this dimension keep their
    /// keys: a non-generic pair writes the attribute, a generic one does not.
    fn untagged(arity: Arity) -> Suffix {
        match arity {
            Arity::Mono => Suffix::Explicit,
            Arity::Generic => Suffix::Implied,
        }
    }

    /// The cell-name tag: empty for [`Self::untagged`], else one letter.
    fn tag(self, arity: Arity) -> &'static str {
        match (self == Suffix::untagged(arity), self) {
            (true, _) => "",
            (false, Suffix::Explicit) => "e",
            (false, Suffix::Implied) => "i",
        }
    }
}

/// Which candidate declares the probed leaf.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Tail {
    /// The type only.
    Type,
    /// The companion module only.
    Module,
    /// Both — the tie-break: the module at an unqualified head, the type
    /// through a written qualifier or below the head.
    Both,
    /// Neither: the name is occupied but the leaf is genuinely absent, so no
    /// reading here owns the path.
    Neither,
}

impl Tail {
    pub const ALL: [Tail; 4] = [Tail::Type, Tail::Module, Tail::Both, Tail::Neither];

    fn tag(self) -> &'static str {
        match self {
            Tail::Type => "T",
            Tail::Module => "M",
            Tail::Both => "B",
            Tail::Neither => "N",
        }
    }

    fn on_type(self) -> bool {
        matches!(self, Tail::Type | Tail::Both)
    }

    fn on_module(self) -> bool {
        matches!(self, Tail::Module | Tail::Both)
    }
}

/// What the *type* contributes the probed leaf as. Each compiles to a different
/// metadata surface, so a resolver that reads one is blind to the others.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum TypeShape {
    /// A record with a static **method** — `WoofWare.PawPrint.TypeInfo`'s shape
    /// (`TypeInfo.NominallyEqual`).
    StaticMethod,
    /// A record with a static **property**. A parameterless `static member` is a
    /// property, not a method, and the two are separate metadata tables.
    StaticProp,
    /// A union case carrying a field, compiled as a `New…` factory method plus a
    /// nested carrier type — `MethodBody.Il`'s shape. Every union here declares a
    /// **second** case, because fsc emits no nested carrier for a single-case
    /// union: that shape's case can only ever be deferred to, which would confound
    /// "we found the case" with "we could name it".
    FieldCase,
    /// A nullary union case, compiled as a static property —
    /// `MethodBody.Abstract`'s shape.
    NullaryCase,
    /// A class with a primary constructor, carrying nothing the probe asks for.
    /// Also planted below the head, beside a module that holds the leaf.
    /// [`Position::Terminal`]'s shape, together with the four below it: a
    /// terminal head must name a *value* for FCS to report anything there at
    /// all, and which kinds do is measured rather than assumed — a struct with a
    /// public constructor binds **nothing** while an enum and a delegate do.
    Ctor,
    /// An F# `exception`, terminal-only.
    Exn,
    /// A **struct** with a public constructor, terminal-only. The cell that
    /// keeps "has a constructor" from being mistaken for the rule.
    StructCtor,
    /// An enum, terminal-only.
    Enum,
    /// A delegate, terminal-only.
    Delegate,
}

impl TypeShape {
    pub const ALL: [TypeShape; 9] = [
        TypeShape::StaticMethod,
        TypeShape::StaticProp,
        TypeShape::FieldCase,
        TypeShape::NullaryCase,
        TypeShape::Ctor,
        TypeShape::Exn,
        TypeShape::StructCtor,
        TypeShape::Enum,
        TypeShape::Delegate,
    ];

    /// Whether this shape holds no leaf — the kinds whose question is "does a
    /// head ending here name a value at all". They are planted at
    /// [`Position::Terminal`], and [`TypeShape::Ctor`] also below the head,
    /// beside a module that holds the leaf.
    fn holds_no_leaf(self) -> bool {
        matches!(
            self,
            TypeShape::Ctor
                | TypeShape::Exn
                | TypeShape::StructCtor
                | TypeShape::Enum
                | TypeShape::Delegate
        )
    }

    fn tag(self) -> &'static str {
        match self {
            TypeShape::StaticMethod => "S",
            TypeShape::StaticProp => "R",
            TypeShape::FieldCase => "F",
            TypeShape::NullaryCase => "U",
            TypeShape::Ctor => "C",
            TypeShape::Exn => "X",
            TypeShape::StructCtor => "V",
            TypeShape::Enum => "N",
            TypeShape::Delegate => "G",
        }
    }

    /// Whether this shape puts the leaf in F#'s *constructor* namespace, the
    /// only one a pattern head searches.
    fn is_case(self) -> bool {
        matches!(self, TypeShape::FieldCase | TypeShape::NullaryCase)
    }
}

/// Where the probe writes the path.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Position {
    /// `let probeResult = <head>.Tail`.
    Expr,
    /// `match x with | <head>.Tail … -> 1 | _ -> 0`.
    Pattern,
    /// `let probeResult = Companion.Enclosing.<head>` — the head **terminates**
    /// the path, fully qualified so it is still the assembly walk and not a bare
    /// name. No tail is walked, so every candidate at the name trivially
    /// "supplies" it and the choice falls entirely to the candidate order: the
    /// shape where preferring a module is wrong, since FCS's expression-position
    /// lookup wants a value and a module is not one (codex review).
    Terminal,
    /// `let probeResult = Companion.Enclosing.<head>.Tail` — the head reached
    /// through a **written** namespace qualifier rather than the enclosing
    /// namespace. FCS then resolves it in the namespace
    /// (`ResolveExprLongIdentInModuleOrNamespace`), which searches types
    /// *before* modules, where an unqualified head
    /// (`ResolveExprLongIdentPrim`) searches modules first — so a type and a
    /// module that both hold the leaf answer differently in the two positions.
    QualifiedExpr,
    /// `let probeResult = Companion.Enclosing.O<head>.<head>.Tail` — the pair
    /// sits **under a module**, `O<head>`, so the head is an inner segment
    /// that a module, not a namespace, is searched for.
    ModuleExpr,
    /// `let probeFn (x : Companion.Enclosing.<head>.Tail) = ()` — the pair
    /// under the namespace, in **type** position. Only a module can hold a
    /// nested type in F#, so the leaf is on the module or nowhere.
    QualifiedType,
    /// `let probeFn (x : Companion.Enclosing.O<head>.<head>.Tail) = ()` — the
    /// pair under a module, in type position.
    ModuleType,
}

impl Position {
    pub const ALL: [Position; 7] = [
        Position::Expr,
        Position::Pattern,
        Position::Terminal,
        Position::QualifiedExpr,
        Position::ModuleExpr,
        Position::QualifiedType,
        Position::ModuleType,
    ];

    /// Whether the probe writes the path as a type.
    pub fn is_type(self) -> bool {
        matches!(self, Position::QualifiedType | Position::ModuleType)
    }

    /// Whether the pair sits under the module `O<head>` rather than directly
    /// under [`PLANT_NS`].
    pub fn under_module(self) -> bool {
        matches!(self, Position::ModuleExpr | Position::ModuleType)
    }

    fn tag(self) -> &'static str {
        match self {
            Position::Expr => "E",
            Position::Pattern => "P",
            Position::Terminal => "T",
            Position::QualifiedExpr => "Q",
            Position::ModuleExpr => "M",
            Position::QualifiedType => "Y",
            Position::ModuleType => "Z",
        }
    }
}

/// A second supplier of the leaf beside the type's own members.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Hazard {
    /// None: the type's members are all there is.
    Plain,
    /// An `[<AutoOpen>]` module in [`EXT_NS`], which the probe opens, extends
    /// the type with `static member Tail (arg : string)`.
    Extension,
    /// The type is a class inheriting a base that declares
    /// `static member Tail (arg : string)`.
    Inherited,
}

impl Hazard {
    pub const ALL: [Hazard; 3] = [Hazard::Plain, Hazard::Extension, Hazard::Inherited];

    /// The cell-name tag: empty for [`Hazard::Plain`], so the cells that
    /// predate this dimension keep their keys.
    fn tag(self) -> &'static str {
        match self {
            Hazard::Plain => "",
            Hazard::Extension => "_x",
            Hazard::Inherited => "_h",
        }
    }
}

/// The namespace the plants — and the probe file — live in: the plant is reached
/// through the probe's own **enclosing namespace**, the tier the decoy's
/// explicit `open` outranks.
pub const PLANT_NS: &str = "Companion.Enclosing";
/// The namespace holding the same-named decoys, which a decoy cell `open`s.
pub const DECOY_NS: &str = "Companion.Decoy";
/// The namespace holding the [`Hazard::Extension`] modules, which such a cell
/// `open`s.
pub const EXT_NS: &str = "Companion.Ext";
/// The leaf every probe asks for.
pub const TAIL: &str = "Tail";
/// The fixture's `<AssemblyName>`.
pub const FIXTURE_ASM: &str = "SemaCompanionFixture";

/// One cell: a `(namespace, name)` holding one of the [`Holder`] shapes, probed
/// through `<name>.Tail`.
#[derive(Clone, Debug)]
pub struct Plant {
    pub name: String,
    pub holder: Holder,
    pub arity: Arity,
    /// How the companion module gets its compiled name; meaningful only for
    /// [`Holder::Both`], and [`Suffix::untagged`] everywhere else.
    pub suffix: Suffix,
    pub tail: Tail,
    pub shape: TypeShape,
    pub position: Position,
    pub decoy: bool,
    pub hazard: Hazard,
}

impl Plant {
    /// Whether this combination is expressible in F# at all. The invalid ones
    /// are excluded rather than silently generated: a fixture that does not
    /// compile fails every cell, and a cell whose probe is nonsense measures the
    /// error recovery rather than the lookup.
    fn valid(&self) -> bool {
        if self.hazard != Hazard::Plain {
            return self.hazard_valid();
        }
        // A leaf can only sit where the holder declares something.
        if self.tail.on_type() && !self.holder.has_type() {
            return false;
        }
        if self.tail.on_module() && !self.holder.has_module() {
            return false;
        }
        // Only a pair has a module whose name the type beside it decides.
        // A terminal cell asks which of the pair a head ending the path names,
        // and its exception shape cannot share a name with a module whose
        // suffix is implied (FS0037), so it keeps the untagged suffix.
        if (self.holder != Holder::Both || self.position == Position::Terminal)
            && self.suffix != Suffix::untagged(self.arity)
        {
            return false;
        }
        // Below the head the probe writes every qualifier, so an `open`ed
        // decoy is never consulted; pin it off.
        if (self.position.under_module() || self.position.is_type()) && self.decoy {
            return false;
        }
        // In type position the leaf is a nested type, which only a module
        // can declare, and the type is a record or a class: the question is
        // which of the pair the segment names, not what the type holds.
        if self.position.is_type()
            && (self.tail.on_type()
                || !matches!(self.shape, TypeShape::StaticMethod | TypeShape::Ctor))
        {
            return false;
        }
        // With no type there is no generic arity to vary; pin it so the cell is
        // not generated twice. The shape is likewise unobservable, and is pinned
        // per position below.
        if !self.holder.has_type() && self.arity != Arity::Mono {
            return false;
        }
        // The kinds that hold no leaf are planted at the terminal position,
        // and every other position asks for a leaf. A terminal cell varies the *kind* rather than the arity, so
        // pin the arity too: an exception, enum or delegate has none to vary.
        // Below the head a class with a primary constructor is the issue's
        // own shape (`type B()` beside `module B`); it holds no leaf.
        let below_head_class = self.shape == TypeShape::Ctor
            && (self.position.under_module() || self.position.is_type())
            && self.holder.has_type()
            && !self.tail.on_type();
        if !below_head_class && self.shape.holds_no_leaf() != (self.position == Position::Terminal)
        {
            return false;
        }
        if self.shape.holds_no_leaf() && self.shape != TypeShape::Ctor && self.arity != Arity::Mono
        {
            return false;
        }
        if !self.holder.has_type()
            && !matches!(self.shape, TypeShape::StaticMethod | TypeShape::Ctor)
        {
            return false;
        }
        // A pattern head searches the constructor namespace: only a union case
        // can answer, so a pattern cell needs the type to contribute the leaf as
        // one. (A module value in pattern position is not a pattern at all —
        // that is an F# error, not a resolution question.)
        if self.position == Position::Pattern && !(self.shape.is_case() && self.tail.on_type()) {
            return false;
        }
        // A terminal head asks for no leaf, so where the leaf lives cannot vary
        // it; pin one value rather than generate the same cell four times. The
        // decoy, the holder and the arity still vary, which is the question.
        if self.position == Position::Terminal && self.tail != Tail::Neither {
            return false;
        }
        true
    }

    /// Whether a [`Hazard`] cell is expressible and asks its question. The
    /// hazard is a static method on the type's side, so the type is a record
    /// or class with a static method, or a class holding no leaf (which only
    /// the hazard then supplies), in an expression position, applied to an
    /// argument. Every leaf takes a `string` or an `int`, so `Neither` still
    /// has the hazard's `Tail`.
    fn hazard_valid(&self) -> bool {
        self.holder.has_type()
            && !(self.tail.on_module() && !self.holder.has_module())
            && (self.holder == Holder::Both || self.suffix == Suffix::untagged(self.arity))
            && !self.decoy
            && match self.shape {
                TypeShape::StaticMethod => true,
                TypeShape::Ctor => !self.tail.on_type(),
                _ => false,
            }
            && matches!(
                self.position,
                Position::Expr | Position::QualifiedExpr | Position::ModuleExpr
            )
    }

    /// The plant's key in the sweep's tables.
    pub fn key(&self) -> &str {
        &self.name
    }

    /// Whether the probe's path type-checks. A [`Tail::Neither`] cell exists to
    /// pin that *nothing* owns the path, and F# rejects it — FCS then reports no
    /// symbol at the head either, so such a cell can hold no expectation about
    /// which candidate the head names. Deriving that from the corpus, rather than
    /// listing the cells, keeps the sweep from silencing a genuine
    /// "we commit where FCS binds nothing".
    pub fn path_type_checks(&self) -> bool {
        match self.position {
            // A terminal head is a *value* only for the kinds FCS binds there:
            // a class's constructor, an exception, an enum, a delegate. A
            // module is not a value, a record or union written bare is `FS0800`,
            // and — the one that reasoning gets wrong — neither is a **struct**,
            // public constructor or not. FCS reports no symbol at all in those
            // cases (measured with `fcs-dump uses`), so the cell can hold no
            // expectation there.
            Position::Terminal => self.holder.has_type() && self.shape != TypeShape::StructCtor,
            // The hazard always supplies a `Tail` taking the probe's argument.
            _ if self.hazard != Hazard::Plain => true,
            _ => self.tail != Tail::Neither,
        }
    }

    /// The type declaration for this plant, empty when it has no type.
    fn type_decl(&self) -> String {
        if !self.holder.has_type() {
            return String::new();
        }
        let name = &self.name;
        let params = self.arity.params();
        let payload = self.arity.payload();
        if self.hazard == Hazard::Inherited {
            // A record cannot inherit, so the type is a class either way; the
            // base precedes it.
            let base = self.base_name();
            let own = match self.shape {
                TypeShape::StaticMethod if self.tail.on_type() => {
                    format!("    static member {TAIL} (arg : int) = \"type\"\n")
                }
                TypeShape::StaticMethod => {
                    "    static member Other (arg : int) = \"type\"\n".into()
                }
                _ => "    member _.Which = \"type\"\n".into(),
            };
            return format!(
                "type {base}() =\n    static member {TAIL} (arg : string) = \"base\"\n\n\
                 type {name}{params}() =\n    inherit {base}()\n{own}"
            );
        }
        match self.shape {
            TypeShape::StaticMethod => {
                let member = if self.tail.on_type() { TAIL } else { "Other" };
                format!(
                    "type {name}{params} =\n    {{ Payload : {payload} }}\n\
                     \n    static member {member} (arg : int) = \"type\"\n"
                )
            }
            TypeShape::StaticProp => {
                let member = if self.tail.on_type() { TAIL } else { "Other" };
                format!(
                    "type {name}{params} =\n    {{ Payload : {payload} }}\n\
                     \n    static member {member} = \"type\"\n"
                )
            }
            TypeShape::FieldCase => {
                let case = if self.tail.on_type() { TAIL } else { "Other" };
                format!("type {name}{params} =\n    | {case} of {payload}\n    | Carrier of int\n")
            }
            TypeShape::NullaryCase => {
                let case = if self.tail.on_type() { TAIL } else { "Other" };
                format!("type {name}{params} =\n    | {case}\n    | Carrier of {payload}\n")
            }
            TypeShape::Ctor => format!("type {name}{params}() =\n    member _.Which = \"type\"\n"),
            TypeShape::Exn => format!("exception {name} of int\n"),
            TypeShape::StructCtor => format!(
                "[<Struct>]\ntype {name} =\n    val Payload : int\n    new (x : int) = {{ Payload = x }}\n"
            ),
            TypeShape::Enum => format!("type {name} =\n    | One = 1\n    | Two = 2\n"),
            TypeShape::Delegate => format!("type {name} = delegate of int -> int\n"),
        }
    }

    /// The plant's declarations — the type, then its companion module — as
    /// they sit in [`PLANT_NS`]: directly, or inside the module `O<name>` for
    /// a [`Position::under_module`] cell.
    fn decls(&self) -> String {
        let decls = format!("{}\n{}\n", self.type_decl(), self.module_decl());
        if !self.position.under_module() {
            return decls;
        }
        let mut out = format!("module {} =\n", self.outer_module());
        for line in decls.lines() {
            if !line.is_empty() {
                out.push_str("    ");
                out.push_str(line);
            }
            out.push('\n');
        }
        out
    }

    /// The base class of a [`Hazard::Inherited`] cell's type.
    fn base_name(&self) -> String {
        format!("Base{}", self.name)
    }

    /// The [`Hazard::Extension`] module, in [`EXT_NS`], that extends the
    /// type. Empty for every other cell.
    fn extension_decl(&self) -> String {
        if self.hazard != Hazard::Extension {
            return String::new();
        }
        let container = if self.position.under_module() {
            format!("{PLANT_NS}.{}", self.outer_module())
        } else {
            PLANT_NS.to_string()
        };
        format!(
            "[<AutoOpen>]\nmodule Ext{name} =\n    type {container}.{name}{params} with\n        \
             static member {TAIL} (arg : string) = \"ext\"\n\n",
            name = self.name,
            params = self.arity.params(),
        )
    }

    /// The module a [`Position::under_module`] cell's pair sits in.
    fn outer_module(&self) -> String {
        format!("O{}", self.name)
    }

    /// The companion-module declaration for this plant, empty when it has none.
    /// It follows the type, which is the order F# accepts for a companion pair.
    fn module_decl(&self) -> String {
        if !self.holder.has_module() {
            return String::new();
        }
        let name = &self.name;
        let leaf = if self.tail.on_module() { TAIL } else { "Other" };
        // In type position the module's leaf is a nested type; beside a
        // hazard it is a function, so the probe's application type-checks
        // whichever leaf FCS takes.
        let body = if self.position.is_type() {
            format!("type {leaf}() =\n        member _.Which = \"module\"")
        } else if self.hazard != Hazard::Plain {
            format!("let {leaf} (arg : string) = \"module\"")
        } else {
            format!("let {leaf} = \"module\"")
        };
        // A module beside a same-named type compiles to a `…Module` IL name
        // the source still spells bare, whether `ModuleSuffix` is written (the
        // shape `List`/`Option` take in FSharp.Core) or implied by the type.
        // The generic pair's untagged cell writes nothing, which keeps its
        // metadata exactly `WoofWare.PawPrint.TypeInfo`'s.
        let suffix = if self.holder == Holder::Both && self.suffix == Suffix::Explicit {
            "[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]\n"
        } else {
            ""
        };
        format!("{suffix}module {name} =\n    {body}\n")
    }

    /// The decoy declaration — a same-named class in [`DECOY_NS`] holding
    /// nothing the probe asks for. Empty for a non-decoy cell.
    fn decoy_decl(&self) -> String {
        if !self.decoy {
            return String::new();
        }
        format!("type {}() =\n    member _.Decoy = 0\n", self.name)
    }

    /// The path the probe writes. A terminal cell writes the plant
    /// **fully qualified** and stops there: it must stay a dotted path (the
    /// assembly walk's subject) rather than become a bare name, which a
    /// different resolver answers.
    pub fn probe_path(&self) -> String {
        match self.position {
            Position::Terminal => format!("{PLANT_NS}.{}", self.name),
            Position::QualifiedExpr | Position::QualifiedType => {
                format!("{PLANT_NS}.{}.{TAIL}", self.name)
            }
            Position::ModuleExpr | Position::ModuleType => {
                format!("{PLANT_NS}.{}.{}.{TAIL}", self.outer_module(), self.name)
            }
            Position::Expr | Position::Pattern => format!("{}.{TAIL}", self.name),
        }
    }

    /// The probe source for this cell.
    pub fn probe_source(&self) -> String {
        let open = if self.decoy {
            format!("open {DECOY_NS}\n\n")
        } else if self.hazard == Hazard::Extension {
            format!("open {EXT_NS}\n\n")
        } else {
            String::new()
        };
        let path = self.probe_path();
        let body = match self.position {
            _ if self.hazard != Hazard::Plain => {
                format!("module Probe =\n    let probeResult = {path} \"abc\"\n")
            }
            Position::Expr
            | Position::Terminal
            | Position::QualifiedExpr
            | Position::ModuleExpr => {
                format!("module Probe =\n    let probeResult = {path}\n")
            }
            Position::QualifiedType | Position::ModuleType => {
                format!("module Probe =\n    let probeFn (x : {path}) = ()\n")
            }
            Position::Pattern => {
                // The case's arity decides whether the pattern takes an
                // argument; a mismatch is an F# error rather than a lookup.
                let arg = if self.shape == TypeShape::FieldCase {
                    " _"
                } else {
                    ""
                };
                format!(
                    "module Probe =\n    let probeFn x =\n        match x with\n        | {path}{arg} -> 1\n        | _ -> 0\n"
                )
            }
        };
        format!("namespace {PLANT_NS}\n\n{open}{body}")
    }

    /// The byte range of the **head** segment inside [`Self::probe_source`] —
    /// the span the candidate-set choice is observable at, and the one the
    /// PawPrint divergences were reported at.
    pub fn head_span(&self, src: &str) -> (usize, usize) {
        let path = self.probe_path();
        let at = src.rfind(&path).expect("probe writes the path");
        // The head is the plant's own segment, which a terminal path puts
        // *last* rather than first.
        match self.position {
            Position::Terminal => (at + path.len() - self.name.len(), at + path.len()),
            Position::QualifiedExpr | Position::QualifiedType => {
                let head = at + PLANT_NS.len() + 1;
                (head, head + self.name.len())
            }
            Position::ModuleExpr | Position::ModuleType => {
                let head = at + PLANT_NS.len() + 1 + self.outer_module().len() + 1;
                (head, head + self.name.len())
            }
            Position::Expr | Position::Pattern => (at, at + self.name.len()),
        }
    }

    /// The byte range a resolved leaf is recorded at: the whole path for a
    /// value, whose member FCS reports over the long identifier, and the last
    /// segment for a type name, which names an entity like any segment.
    pub fn leaf_span(&self, src: &str) -> (usize, usize) {
        let (start, end) = self.path_span(src);
        if self.position.is_type() {
            (end - TAIL.len(), end)
        } else {
            (start, end)
        }
    }

    /// The byte range of the **whole path**.
    pub fn path_span(&self, src: &str) -> (usize, usize) {
        let path = self.probe_path();
        let at = src.rfind(&path).expect("probe writes the path");
        (at, at + path.len())
    }
}

/// Every valid cell, in a deterministic order.
pub fn corpus() -> Vec<Plant> {
    let mut out = Vec::new();
    for holder in Holder::ALL {
        for arity in Arity::ALL {
            for suffix in Suffix::ALL {
                for tail in Tail::ALL {
                    for shape in TypeShape::ALL {
                        for position in Position::ALL {
                            for decoy in [false, true] {
                                for hazard in Hazard::ALL {
                                    let name = format!(
                                        "C{}{}{}{}{}{}{}{}",
                                        holder.tag(),
                                        arity.tag(),
                                        suffix.tag(arity),
                                        tail.tag(),
                                        shape.tag(),
                                        position.tag(),
                                        if decoy { "D" } else { "X" },
                                        hazard.tag(),
                                    );
                                    let plant = Plant {
                                        name,
                                        holder,
                                        arity,
                                        suffix,
                                        tail,
                                        shape,
                                        position,
                                        decoy,
                                        hazard,
                                    };
                                    if plant.valid() {
                                        out.push(plant);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

/// `Generated.fs` for `tests/fixtures/companion_env`.
pub fn fixture_source(plants: &[Plant], carriers: &[CarrierCell]) -> String {
    let mut out = String::from(
        "// GENERATED by crates/sema/tests/all/common/companion_corpus.rs — do not edit.\n",
    );
    out.push_str(&format!("\nnamespace {PLANT_NS}\n\n"));
    for plant in plants {
        out.push_str(&plant.decls());
    }
    out.push_str(&format!("\nnamespace {DECOY_NS}\n\n"));
    for plant in plants {
        out.push_str(&plant.decoy_decl());
    }
    // A namespace F# will not accept as empty: every cell may be non-decoy.
    out.push_str("type DecoyAnchor() =\n    member _.Anchor = 0\n");
    out.push_str(&format!("\nnamespace {EXT_NS}\n\n"));
    for plant in plants {
        out.push_str(&plant.extension_decl());
    }
    out.push_str("type ExtAnchor() =\n    member _.Anchor = 0\n");
    for (ns, side) in [(LOW_NS, Side::Low), (HIGH_NS, Side::High)] {
        out.push_str(&format!("\nnamespace {ns}\n\n"));
        for cell in carriers {
            out.push_str(&cell.decls(side));
        }
        out.push_str("type Anchor() =\n    member _.Anchor = 0\n");
    }
    out
}

/// The namespace whose real types a [`CarrierCell`] path should reach.
pub const LOW_NS: &str = "Companion.Low";
/// The namespace whose same path passes through a union.
pub const HIGH_NS: &str = "Companion.High";
/// The leaf of every [`CarrierCell`] path: a real class in [`LOW_NS`], a
/// field-carrying union case (compiled to a nested class) in [`HIGH_NS`].
pub const CARRIER_LEAF: &str = "C";

/// Which namespace a declaration of a [`CarrierCell`] goes in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Side {
    Low,
    High,
}

/// How many segments separate a [`CarrierCell`]'s head from the union in
/// [`HIGH_NS`]'s reading of the path.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum UnionDepth {
    /// The head is the union: `U.C`.
    Head,
    /// `A.U.C`.
    One,
    /// `A.P.U.C`, the review's shape.
    Two,
    /// `A.P.Q.U.C`.
    Three,
}

impl UnionDepth {
    pub const ALL: [UnionDepth; 4] = [
        UnionDepth::Head,
        UnionDepth::One,
        UnionDepth::Two,
        UnionDepth::Three,
    ];

    fn tag(self) -> &'static str {
        match self {
            UnionDepth::Head => "0",
            UnionDepth::One => "1",
            UnionDepth::Two => "2",
            UnionDepth::Three => "3",
        }
    }

    /// The modules between the head module and the union, outermost first.
    fn inner(self) -> &'static [&'static str] {
        match self {
            UnionDepth::Head | UnionDepth::One => &[],
            UnionDepth::Two => &["P"],
            UnionDepth::Three => &["P", "Q"],
        }
    }
}

/// One path written through two opened namespaces, [`LOW_NS`] holding it as
/// modules down to a real class, [`HIGH_NS`] as modules down to a union
/// whose case of the leaf's name compiles to a nested carrier class.
#[derive(Clone, Debug)]
pub struct CarrierCell {
    pub name: String,
    pub depth: UnionDepth,
    /// Whether each module of [`HIGH_NS`]'s reading below the head has a
    /// same-named class beside it, as the review's `P` did.
    pub pair: bool,
    /// Whether [`HIGH_NS`] is opened last, and so searched first.
    pub high_last: bool,
    /// Whether the path is written as a type, or applied as an expression.
    pub is_type: bool,
}

impl CarrierCell {
    /// The path's segments after the head.
    fn rest(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = self.depth.inner().to_vec();
        if self.depth != UnionDepth::Head {
            out.push("U");
        }
        out.push(CARRIER_LEAF);
        out
    }

    /// The path the probe writes: the head is the cell's name.
    pub fn probe_path(&self) -> String {
        let mut out = self.name.clone();
        for seg in self.rest() {
            out.push('.');
            out.push_str(seg);
        }
        out
    }

    pub fn probe_source(&self) -> String {
        let (first, second) = if self.high_last {
            (LOW_NS, HIGH_NS)
        } else {
            (HIGH_NS, LOW_NS)
        };
        let path = self.probe_path();
        let body = if self.is_type {
            format!("module Probe =\n    let probeFn (x : {path}) = ()\n")
        } else {
            format!("module Probe =\n    let probeResult = {path} 1\n")
        };
        format!("namespace {PLANT_NS}\n\nopen {first}\nopen {second}\n\n{body}")
    }

    pub fn head_span(&self, src: &str) -> (usize, usize) {
        let at = src
            .rfind(&self.probe_path())
            .expect("probe writes the path");
        (at, at + self.name.len())
    }

    /// The last segment in type position, the whole path in an expression.
    pub fn leaf_span(&self, src: &str) -> (usize, usize) {
        let path = self.probe_path();
        let at = src.rfind(&path).expect("probe writes the path");
        if self.is_type {
            (at + path.len() - CARRIER_LEAF.len(), at + path.len())
        } else {
            (at, at + path.len())
        }
    }

    /// This cell's declarations in one namespace.
    fn decls(&self, side: Side) -> String {
        let leaf = CARRIER_LEAF;
        let (union_name, modules): (&str, Vec<&str>) = match self.depth {
            UnionDepth::Head => (&self.name, Vec::new()),
            _ => {
                let mut m = vec![self.name.as_str()];
                m.extend(self.depth.inner());
                ("U", m)
            }
        };
        let innermost = match side {
            Side::Low => format!(
                "module {union_name} =\n    type {leaf}(x : int) =\n        member _.Which = \"low\"\n"
            ),
            Side::High => format!("type {union_name} =\n    | {leaf} of int\n    | D of string\n"),
        };
        // Wrap from the inside out. Below the head a high-side module has a
        // same-named class beside it when the cell pairs them.
        let mut body = innermost;
        for (depth, module) in modules.iter().enumerate().rev() {
            let mut wrapped = String::new();
            if side == Side::High && self.pair && depth > 0 {
                wrapped.push_str(&format!(
                    "type {module}() =\n    member _.Which = \"class\"\n\n"
                ));
            }
            wrapped.push_str(&format!("module {module} =\n"));
            for line in body.lines() {
                if !line.is_empty() {
                    wrapped.push_str("    ");
                    wrapped.push_str(line);
                }
                wrapped.push('\n');
            }
            body = wrapped;
        }
        body.push('\n');
        body
    }
}

/// Every [`CarrierCell`], in a deterministic order.
pub fn carriers() -> Vec<CarrierCell> {
    let mut out = Vec::new();
    for depth in UnionDepth::ALL {
        for pair in [false, true] {
            // Only a module below the head can have a class beside it.
            if pair && depth.inner().is_empty() {
                continue;
            }
            for high_last in [false, true] {
                for is_type in [false, true] {
                    out.push(CarrierCell {
                        name: format!(
                            "K{}{}{}{}",
                            depth.tag(),
                            if pair { "p" } else { "s" },
                            if high_last { "h" } else { "l" },
                            if is_type { "Y" } else { "E" },
                        ),
                        depth,
                        pair,
                        high_last,
                        is_type,
                    });
                }
            }
        }
    }
    out
}
