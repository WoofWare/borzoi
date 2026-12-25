//! The **pattern-bound capitals grid**: a capitalised name that a module-level
//! pattern binds, used from outside the binding.
//!
//! F# reads a capitalised name in a pattern as a constructor where one is in
//! scope, and binds it as a value where none is. The walk cannot always tell
//! which ([`Reads`]), so it gives the name no identity: a use that F# reads as
//! that value has to decline, whatever else holds the name, and where the pattern
//! binds nothing the walk may not act on the value either.
//!
//! Each [`FORMS`] row is crossed with each [`Route`] from a use to the binding
//! and each [`Rival`] that holds the name too, and each name is used as a value,
//! as the head of a path and as a pattern. Whatever we commit must be what FCS
//! reads there. Where the pattern binds the name FCS must read the binding, or
//! the row tests nothing; and what the binding does not take must still be
//! answered: the lower-case names of its pattern, and a rival that comes after
//! it.

use std::fmt::Write as _;
use std::path::PathBuf;

use crate::common::{
    ensure_fsharp_core_dll, ensure_system_runtime_dll, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project, unmodelled_project_binder_failures,
};
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::par_map::par_map;
use borzoi_sema::{AssemblyEnv, Resolution, resolve_project_files};

/// What binds the name in a form, and so what the walk can say of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum By {
    /// The name on its own, a binder whatever is in scope: the walk interns it.
    Itself,
    /// A pattern.
    APattern,
    /// One in a `[<Literal>]`, which a later pattern tests for.
    ALiteralsPattern,
    /// One that keeps the name to its module.
    APrivatePattern,
}

/// What a pattern makes of the name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Reads {
    /// A value: no case of the name is in scope.
    AValue,
    /// A reference to a case. The walk cannot settle on the case, since between it
    /// and the pattern the file opens a module whose names nothing lists.
    ACase,
}

/// A module-level binding that binds `@N` to `@V`, of type `@T`, and other names
/// from `@o`; and `@N`'s declaration in a signature.
const FORMS: &[(&str, &str, By)] = &[
    ("let @N = @V", VAL, By::Itself),
    ("let @N : _ = @V", VAL, By::Itself),
    ("let @N, @oa = @V, 2", VAL, By::APattern),
    ("let @oa, @N = 1, @V", VAL, By::APattern),
    ("let @oa, (@N, @ob) = 1, (@V, 3)", VAL, By::APattern),
    ("let (@N, @oa), @ob = (@V, 1), 2", VAL, By::APattern),
    ("let struct (@N, @oa) = struct (@V, 2)", VAL, By::APattern),
    ("let (@N) = @V", VAL, By::APattern),
    ("let (@N : _) = @V", VAL, By::APattern),
    (
        "let mutable (@N : _) = @V",
        "val mutable @N : @T",
        By::APattern,
    ),
    (
        "[<Literal>]\nlet (@N) = 1",
        "[<Literal>]\nval @N : int = 1",
        By::ALiteralsPattern,
    ),
    ("let (@N as @oa) = @V", VAL, By::APattern),
    ("let (@oa as @N) = @V", VAL, By::APattern),
    ("let (@N & @oa) = @V", VAL, By::APattern),
    ("let (@oa & @N) = @V", VAL, By::APattern),
    ("let (@N, 1 | @N, _) = @V, 2", VAL, By::APattern),
    ("let [ @N; @oa ] = [ @V; @V ]", VAL, By::APattern),
    ("let [| @N; @oa |] = [| @V; @V |]", VAL, By::APattern),
    ("let (@N :: @oa) = [ @V ]", VAL, By::APattern),
    ("let { contents = @N } = ref @V", VAL, By::APattern),
    ("let (Some @N) = Some @V", VAL, By::APattern),
    // The walk does not resolve a case through an abbreviation of its type.
    (
        "type @t = @T option\nlet (@t.Some @N) = Some @V",
        VAL,
        By::APattern,
    ),
    (
        "let (KeyValue (@N, @oa)) = System.Collections.Generic.KeyValuePair (@V, 2)",
        VAL,
        By::APattern,
    ),
    ("let ((:? @T as @N) : obj) = box @V", VAL, By::APattern),
    ("let private @N, @oa = @V, 2", "", By::APrivatePattern),
];

const VAL: &str = "val @N : @T";

/// A name, and a member that its rivals have.
type Name = (&'static str, &'static str);

/// Classes of FSharp.Core that a file constructs with no `open`, and none of the
/// attributes that the programs write.
const CLASSES: &[Name] = &[
    ("AbstractClassAttribute", "TypeId"),
    ("AllowNullLiteralAttribute", "TypeId"),
    ("AutoSerializableAttribute", "TypeId"),
    ("CLIEventAttribute", "TypeId"),
    ("CLIMutableAttribute", "TypeId"),
    ("ClassAttribute", "TypeId"),
    ("CompilationSourceNameAttribute", "TypeId"),
    ("CompiledNameAttribute", "TypeId"),
    ("CustomComparisonAttribute", "TypeId"),
    ("CustomEqualityAttribute", "TypeId"),
    ("CustomOperationAttribute", "TypeId"),
    ("DefaultValueAttribute", "TypeId"),
    ("EntryPointAttribute", "TypeId"),
    ("EqualityConditionalOnAttribute", "TypeId"),
    ("ExperimentalAttribute", "TypeId"),
    ("GeneralizableValueAttribute", "TypeId"),
    ("InterfaceAttribute", "TypeId"),
    ("MeasureAttribute", "TypeId"),
    ("NoComparisonAttribute", "TypeId"),
    ("NoEqualityAttribute", "TypeId"),
    ("OptionalArgumentAttribute", "TypeId"),
    ("ReflectedDefinitionAttribute", "TypeId"),
    ("SealedAttribute", "TypeId"),
    ("StructAttribute", "TypeId"),
    ("VolatileFieldAttribute", "TypeId"),
];

/// Modules and types of FSharp.Core that a path starts from with no `open`.
const MODULES: &[Name] = &[
    ("Array", "length"),
    ("Array2D", "length1"),
    ("Array3D", "length1"),
    ("Array4D", "length1"),
    ("Async", "Sleep"),
    ("Checked", "int"),
    ("ComparisonIdentity", "Structural"),
    ("Event", "map"),
    ("ExtraTopLevelOperators", "printfn"),
    ("FuncConvert", "ToFSharpFunc"),
    ("HashIdentity", "Structural"),
    ("LanguagePrimitives", "GenericEquality"),
    ("List", "length"),
    ("Map", "empty"),
    ("NonStructuralComparison", "compare"),
    ("Observable", "map"),
    ("Operators", "ignore"),
    ("Option", "map"),
    ("Printf", "printfn"),
    ("Result", "map"),
    ("Seq", "length"),
    ("Set", "empty"),
    ("String", "length"),
    ("Unchecked", "defaultof"),
    ("ValueOption", "map"),
];

/// Types of `System` that construct and have a static member.
const SYSTEM_TYPES: &[Name] = &[
    ("Boolean", "TrueString"),
    ("Byte", "MaxValue"),
    ("Char", "MaxValue"),
    ("DateOnly", "MinValue"),
    ("DateTime", "Now"),
    ("DateTimeOffset", "Now"),
    ("Decimal", "Zero"),
    ("Double", "NaN"),
    ("EventArgs", "Empty"),
    ("Guid", "Empty"),
    ("Half", "Zero"),
    ("Index", "Start"),
    ("Int16", "MaxValue"),
    ("Int32", "MaxValue"),
    ("Int64", "MaxValue"),
    ("IntPtr", "Zero"),
    ("Random", "Shared"),
    ("Range", "All"),
    ("SByte", "MaxValue"),
    ("Single", "NaN"),
    ("String", "Empty"),
    ("TimeOnly", "MinValue"),
    ("TimeSpan", "Zero"),
    ("UInt16", "MaxValue"),
    ("Uri", "SchemeDelimiter"),
];

/// Static members of `System.Environment`.
const ENVIRONMENT: &[Name] = &[
    ("CommandLine", "Length"),
    ("CurrentDirectory", "Length"),
    ("CurrentManagedThreadId", "Length"),
    ("Exit", "Length"),
    ("ExitCode", "Length"),
    ("ExpandEnvironmentVariables", "Length"),
    ("FailFast", "Length"),
    ("GetCommandLineArgs", "Length"),
    ("GetEnvironmentVariable", "Length"),
    ("GetFolderPath", "Length"),
    ("GetLogicalDrives", "Length"),
    ("HasShutdownStarted", "Length"),
    ("Is64BitProcess", "Length"),
    ("MachineName", "Length"),
    ("NewLine", "Length"),
    ("OSVersion", "Platform"),
    ("ProcessId", "Length"),
    ("ProcessPath", "Length"),
    ("ProcessorCount", "Length"),
    ("StackTrace", "Length"),
    ("SystemDirectory", "Length"),
    ("TickCount", "Length"),
    ("UserDomainName", "Length"),
    ("UserName", "Length"),
    ("Version", "Major"),
];

/// How a use reaches the module that holds the bindings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Route {
    /// It is in that module.
    InPlace,
    /// Another module of the file.
    OpenedHere,
    AutoOpenedHere,
    QualifiedHere,
    /// A module of an earlier file.
    Opened,
    OpenedWithASignature,
    AutoOpenedAtTheRoot,
    AutoOpenedByItsNamespace,
    AutoOpenedInItsNamespace,
    /// The module's namespace is a library's too.
    AutoOpenedByASharedNamespace,
    Qualified,
    /// The module has the name of a library's namespace.
    QualifiedByANamespacesName,
}

/// What holds the names beside the bindings and, in every case, a library.
///
/// A union case in scope at the bindings makes their names references to it, so
/// no row has one there.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Rival {
    Nothing,
    /// An earlier file's module, which the bindings' module comes after: a value,
    /// a union case or a module of each name.
    Values,
    Cases,
    Modules,
    /// One that comes after the bindings' module.
    ValuesAfterwards,
    /// A union named so, with a case `Cased`: in the earlier file's module, in the
    /// bindings' own module below them, or in both.
    Unions,
    UnionsBelow,
    UnionsOnBothSides,
    /// The bindings' own module, below them: a union case of each name.
    CasesBelow,
    /// An earlier file of the bindings' own namespace: a value of each name in an
    /// `[<AutoOpen>]` module.
    NamespaceValues,
    /// The bindings' own file, below their module: a union case of each name in
    /// the namespace, which F# adds before the module. Alone, or beside the
    /// values.
    NamespaceCasesBelow,
    NamespaceValuesAndCasesBelow,
    /// The union, in a later file of the namespace.
    NamespaceCasesAfterwards,
}

impl Route {
    const ALL: [Route; 12] = [
        Route::InPlace,
        Route::OpenedHere,
        Route::AutoOpenedHere,
        Route::QualifiedHere,
        Route::Opened,
        Route::OpenedWithASignature,
        Route::AutoOpenedAtTheRoot,
        Route::AutoOpenedByItsNamespace,
        Route::AutoOpenedInItsNamespace,
        Route::AutoOpenedByASharedNamespace,
        Route::Qualified,
        Route::QualifiedByANamespacesName,
    ];

    /// Whether one file holds the bindings and the uses.
    fn is_here(self) -> bool {
        matches!(
            self,
            Route::InPlace | Route::OpenedHere | Route::AutoOpenedHere | Route::QualifiedHere
        )
    }

    /// The module that a use names, if it names one.
    fn qualifier(self) -> Option<&'static str> {
        match self {
            Route::Qualified | Route::QualifiedHere => Some("Environment"),
            Route::QualifiedByANamespacesName => Some("System"),
            _ => None,
        }
    }

    /// The names bound, each list one to a form.
    fn names(self) -> &'static [&'static [Name]] {
        match self {
            Route::Qualified | Route::QualifiedHere => &[ENVIRONMENT],
            Route::QualifiedByANamespacesName | Route::AutoOpenedByASharedNamespace => {
                &[SYSTEM_TYPES]
            }
            _ => &[CLASSES, MODULES],
        }
    }

    fn rivals(self) -> &'static [Rival] {
        use Rival::*;
        match self {
            Route::AutoOpenedByASharedNamespace | Route::QualifiedByANamespacesName => &[Nothing],
            // What the file opens first is in scope at the bindings.
            Route::InPlace | Route::AutoOpenedHere => &[
                Nothing,
                Values,
                Modules,
                ValuesAfterwards,
                Unions,
                UnionsBelow,
                UnionsOnBothSides,
                CasesBelow,
            ],
            // The file's own module, even with an ordinary `let`, loses to an
            // opened namespace's module or union of its name (#2112).
            Route::QualifiedHere => &[
                Nothing,
                Modules,
                ValuesAfterwards,
                Unions,
                UnionsBelow,
                UnionsOnBothSides,
                CasesBelow,
            ],
            Route::OpenedHere | Route::Opened | Route::Qualified => &[
                Nothing,
                Values,
                Cases,
                Modules,
                ValuesAfterwards,
                Unions,
                UnionsBelow,
                UnionsOnBothSides,
                CasesBelow,
            ],
            Route::OpenedWithASignature => &[Nothing, Values, Cases, Modules, ValuesAfterwards],
            Route::AutoOpenedAtTheRoot => &[Nothing, Values, ValuesAfterwards, CasesBelow],
            Route::AutoOpenedInItsNamespace => &[
                Nothing,
                ValuesAfterwards,
                CasesBelow,
                NamespaceValues,
                NamespaceCasesBelow,
                NamespaceValuesAndCasesBelow,
                NamespaceCasesAfterwards,
            ],
            Route::AutoOpenedByItsNamespace => &[
                Nothing,
                Values,
                Cases,
                Modules,
                ValuesAfterwards,
                Unions,
                UnionsBelow,
                UnionsOnBothSides,
                CasesBelow,
                NamespaceValues,
                NamespaceCasesBelow,
                NamespaceValuesAndCasesBelow,
                NamespaceCasesAfterwards,
            ],
        }
    }

    /// Whether F# reads the bindings in a value's place, rather than `rival`.
    fn bindings_win(self, rival: Rival) -> bool {
        match rival {
            Rival::ValuesAfterwards | Rival::NamespaceCasesAfterwards => false,
            // An `open` adds a module's values after its cases.
            Rival::CasesBelow => self != Route::InPlace,
            _ => true,
        }
    }

    /// Whether the walk answers a use of what an ordinary `let` binds there,
    /// beside `rival`. It lists no value of an earlier file's root-level
    /// `[<AutoOpen>]` module or of a file with no header, and settles few paths
    /// whose module has the name of something else.
    fn is_answered(self, rival: Rival, headerless: bool) -> bool {
        match self {
            Route::AutoOpenedAtTheRoot
            | Route::QualifiedByANamespacesName
            | Route::QualifiedHere => false,
            Route::Qualified => self.bindings_win(rival),
            Route::InPlace => true,
            _ => !headerless,
        }
    }
}

/// What a use is, of the name a form binds or of another.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum As {
    Value,
    Head,
    Pattern,
    /// The type of a case `Cased`, in an expression and in a pattern.
    CasesType,
    CasesTypeInAPattern,
    /// A value too, of a lower-case name that the same pattern binds.
    Other,
}

struct Use {
    form: usize,
    as_: As,
    /// The path as written.
    path: String,
    /// Where it starts in the last file.
    at: usize,
    /// How many of its names lead to the bound one, that one included.
    depth: usize,
}

struct Program {
    route: Route,
    rival: Rival,
    reads: Reads,
    headerless: bool,
    /// The uses are in the last.
    files: Vec<(&'static str, String)>,
    uses: Vec<Use>,
    /// The file that declares the bound names, and the text that does.
    declared: (&'static str, String),
}

/// `text`, one level in.
fn indented(text: &str) -> String {
    text.lines().map(|line| format!("    {line}\n")).collect()
}

/// Each name a program's patterns have, with a number of its own and its form's
/// index.
fn names_of(route: Route, reads: Reads) -> impl Iterator<Item = (usize, usize, Name)> {
    let all = route.names().iter().enumerate().flat_map(|(list, names)| {
        assert_eq!(names.len(), FORMS.len());
        let numbered = names.iter().enumerate();
        numbered.map(move |(form, name)| (list * FORMS.len() + form, form, *name))
    });
    // A reference is no literal, and has no access of its own.
    all.filter(move |&(_, form, _)| {
        reads == Reads::AValue
            || !matches!(FORMS[form].2, By::ALiteralsPattern | By::APrivatePattern)
    })
}

/// `text` for the index of each name's form, about that name, one after another.
fn each_name(route: Route, reads: Reads, text: impl Fn(usize) -> &'static str) -> String {
    let (value, of_type) = match reads {
        Reads::AValue => ("{| @M = 1; Cased = 2 |}", "{| @M : int; Cased : int |}"),
        Reads::ACase => ("Settled.@N", "Settled.Kinds"),
    };
    let mut out = String::new();
    for (i, form, (name, member)) in names_of(route, reads) {
        let text = text(form)
            .replace("@V", value)
            .replace("@T", of_type)
            .replace("@N", name)
            .replace("@M", member)
            .replace("@o", &format!("other{i}"))
            .replace("@t", &format!("Short{i}"));
        let _ = writeln!(out, "{text}");
    }
    out
}

fn program(route: Route, rival: Rival, reads: Reads, headerless: bool) -> Program {
    let each_name = |text: fn(usize) -> &'static str| each_name(route, reads, text);
    let values = each_name(|_| "let @N = {| @M = 0; Cased = 0 |}");
    let cases = each_name(|_| "    | @N");
    let unions = each_name(|_| "type @N =\n    | Cased\n    | Other");
    let union = format!("type Rivals =\n{cases}");
    let mut files: Vec<(&'static str, String)> = Vec::new();

    // A rival that is a file of its own.
    let rival_module = |held: &str| match route.qualifier() {
        None => format!("module Rival\n\n{held}"),
        Some(name) => format!("module Rival.{name}\n\n{held}"),
    };
    let rival_file = match (rival, route.qualifier()) {
        // In scope before the holder, as its module is.
        (Rival::Values, _) if route == Route::AutoOpenedAtTheRoot => {
            Some(format!("[<AutoOpen>]\nmodule Rival\n\n{values}"))
        }
        (Rival::Values | Rival::ValuesAfterwards, _) => Some(rival_module(&values)),
        (Rival::Modules, _) => Some(rival_module(&each_name(|_| "module @N =\n    let @M = 0"))),
        (Rival::Unions | Rival::UnionsOnBothSides, _) => Some(rival_module(&unions)),
        (Rival::Cases, None) => Some(rival_module(&union)),
        // A path finds a case that is not in scope itself.
        (Rival::Cases, Some(name)) => Some(format!(
            "namespace Rival\n\n[<RequireQualifiedAccess>]\ntype {name} =\n{cases}"
        )),
        _ => None,
    };
    let opens_rival = rival_file
        .as_ref()
        .is_some_and(|text| !text.starts_with("[<AutoOpen>]"));
    files.extend(rival_file.map(|text| ("Rival.fs", text)));
    if matches!(
        rival,
        Rival::NamespaceValues | Rival::NamespaceValuesAndCasesBelow
    ) {
        files.push((
            "OwnValues.fs",
            format!(
                "namespace Own\n\n[<AutoOpen>]\nmodule Earlier =\n{}",
                indented(&values)
            ),
        ));
    }

    // The bindings, with what their module opens for them and holds below them.
    let above = match reads {
        Reads::AValue => "",
        Reads::ACase => {
            files.push((
                "Settled.fs",
                format!("module Settled\n\ntype Kinds =\n{cases}"),
            ));
            files.push((
                "Unlisted.fs",
                "module Unlisted\n\n[<AutoOpen>]\ntype Statics =\n    static member Anchor = 1\n"
                    .to_string(),
            ));
            "open Settled\nopen Unlisted\n"
        }
    };
    let bindings = each_name(|form| FORMS[form].0);
    let below = match rival {
        Rival::CasesBelow => union.as_str(),
        Rival::UnionsBelow | Rival::UnionsOnBothSides => unions.as_str(),
        _ => "",
    };
    let flat = format!("{above}{bindings}{below}");
    let nested = indented(&flat);
    let beneath = match rival {
        Rival::NamespaceCasesBelow | Rival::NamespaceValuesAndCasesBelow => {
            format!("\n{union}")
        }
        _ => String::new(),
    };
    let signature = each_name(|form| FORMS[form].1);
    if route == Route::OpenedWithASignature {
        files.push(("Holder.fsi", format!("module Own.Held\n\n{signature}")));
    }
    let holder = match route {
        Route::Opened | Route::OpenedWithASignature => format!("module Own.Held\n\n{flat}"),
        Route::AutoOpenedAtTheRoot => format!("[<AutoOpen>]\nmodule Held\n\n{flat}"),
        Route::AutoOpenedByItsNamespace | Route::AutoOpenedInItsNamespace => {
            format!("namespace Own\n\n[<AutoOpen>]\nmodule Held =\n{nested}{beneath}")
        }
        Route::AutoOpenedByASharedNamespace => {
            format!("namespace System\n\n[<AutoOpen>]\nmodule Held =\n{nested}")
        }
        Route::Qualified => format!("module Own.Environment\n\n{flat}"),
        Route::QualifiedByANamespacesName => format!("module System\n\n{flat}"),
        Route::InPlace | Route::OpenedHere | Route::AutoOpenedHere | Route::QualifiedHere => {
            String::new()
        }
    };
    if !route.is_here() {
        files.push(("Holder.fs", holder));
    }
    if rival == Rival::NamespaceCasesAfterwards {
        files.push(("OwnCases.fs", format!("namespace Own\n\n{union}")));
    }

    // The probe file: its header, what it opens or declares, and the uses.
    let header = match (headerless, route) {
        (true, _) => "",
        (false, Route::AutoOpenedInItsNamespace) => "module Own.Probe\n\n",
        (false, _) => "module Probe\n\n",
    };
    let (first, last) = match (opens_rival, rival) {
        (false, _) => ("", ""),
        (true, Rival::ValuesAfterwards) => ("", "open Rival\n"),
        (true, _) => ("open Rival\n", ""),
    };
    let opened = match route {
        Route::InPlace => format!("open System\n{first}{flat}"),
        // The rival's cases must not be in scope at the bindings.
        Route::OpenedHere => {
            format!("open System\nmodule Held =\n{nested}\n{first}open Held\n")
        }
        Route::AutoOpenedHere => {
            format!("open System\n{first}[<AutoOpen>]\nmodule Held =\n{nested}\n")
        }
        Route::QualifiedHere => {
            format!("open System\n{first}module Environment =\n{nested}\n")
        }
        Route::Opened | Route::OpenedWithASignature => {
            format!("open System\n{first}open Own.Held\n")
        }
        Route::AutoOpenedByItsNamespace | Route::Qualified => {
            format!("open System\n{first}open Own\n")
        }
        Route::AutoOpenedByASharedNamespace | Route::QualifiedByANamespacesName => {
            "open System\n".to_string()
        }
        // In scope before the file opens anything.
        Route::AutoOpenedAtTheRoot | Route::AutoOpenedInItsNamespace => String::new(),
    };
    let mut probe = format!("{header}{opened}{last}\n");
    let has_unions = matches!(
        rival,
        Rival::Unions | Rival::UnionsBelow | Rival::UnionsOnBothSides
    );
    let uses = write_uses(&mut probe, route, reads, has_unions);
    files.push(("Probe.fs", probe));

    let declared = match route {
        Route::OpenedWithASignature => ("Holder.fsi", signature),
        Route::OpenedHere | Route::AutoOpenedHere | Route::QualifiedHere => {
            ("Probe.fs", indented(&bindings))
        }
        Route::InPlace => ("Probe.fs", bindings),
        Route::AutoOpenedByItsNamespace
        | Route::AutoOpenedInItsNamespace
        | Route::AutoOpenedByASharedNamespace => ("Holder.fs", indented(&bindings)),
        _ => ("Holder.fs", bindings),
    };
    Program {
        route,
        rival,
        reads,
        headerless,
        files,
        uses,
        declared,
    }
}

/// Write the uses at the end of `probe`: those of a type's case too, where the
/// names have types.
fn write_uses(probe: &mut String, route: Route, reads: Reads, has_unions: bool) -> Vec<Use> {
    let mut uses = Vec::new();
    let qualified = |name: &str| match route.qualifier() {
        Some(module) => format!("{module}.{name}"),
        None => name.to_string(),
    };
    let depth = 1 + usize::from(route.qualifier().is_some());
    for (i, form, (name, member)) in names_of(route, reads) {
        let mut push = |as_: As, before: String, path: String, after: &str| {
            let at = probe.len() + before.len();
            let _ = writeln!(probe, "{before}{path}{after}");
            uses.push(Use {
                form,
                as_,
                path,
                at,
                depth,
            });
        };
        push(
            As::Value,
            format!("let value{i} () = "),
            qualified(name),
            "",
        );
        push(
            As::Head,
            format!("let head{i} () = "),
            format!("{}.{member}", qualified(name)),
            "",
        );
        // Nothing is beside the type where the value is out of reach.
        if has_unions && FORMS[form].2 != By::APrivatePattern {
            let case = format!("{}.Cased", qualified(name));
            push(
                As::CasesType,
                format!("let case{i} () = "),
                case.clone(),
                "",
            );
            push(
                As::CasesTypeInAPattern,
                format!("let caseOf{i} v = match v with "),
                case,
                " -> 1 | _ -> 0",
            );
        }
        // The signature declares none of the other names.
        if FORMS[form].0.contains("@oa") && route != Route::OpenedWithASignature {
            push(
                As::Other,
                format!("let second{i} () = "),
                qualified(&format!("other{i}a")),
                "",
            );
        }
        if route.qualifier().is_none() {
            push(
                As::Pattern,
                format!("let pattern{i} v = match v with "),
                name.to_string(),
                " -> 1 | _ -> 0",
            );
        }
    }
    uses
}

/// What went wrong in `program`, and how many of its uses we commit.
fn grade(program: &Program, env: &AssemblyEnv) -> (Vec<String>, usize) {
    let &Program {
        route,
        rival,
        reads,
        headerless,
        ..
    } = program;
    let label = format!(
        "{route:?} beside {rival:?}, read as {reads:?}{}",
        if headerless { ", no header" } else { "" }
    );
    let tree: Vec<(&str, &str)> = program
        .files
        .iter()
        .map(|(n, s)| (*n, s.as_str()))
        .collect();
    let (_, written) = fixture_tree("pattern_bound_capitals", &tree);
    let paths: Vec<PathBuf> = written.iter().map(|(path, _)| path.clone()).collect();
    let refs: Vec<&std::path::Path> = paths.iter().map(PathBuf::as_path).collect();
    let fcs = parse_fcs_uses_project(&invoke_fcs_dump_project_with_refs(&refs, &[]), &written);
    let proj = resolve_project_files(&project(&tree), env);
    let mut failures = unmodelled_project_binder_failures(&label, &proj, &written, &fcs);
    let last = paths.len() - 1;
    let of = |i: usize| {
        fcs.iter()
            .find(|f| f.path.file_name() == paths[i].file_name())
            .unwrap_or_else(|| panic!("{label}: FCS reports {:?}", paths[i]))
    };
    for (i, (name, _)) in tree[..last].iter().enumerate() {
        let errors = &of(i).errors;
        if !errors.is_empty() {
            failures.push(format!("{label}: FCS rejects {name}: {errors:?}"));
        }
    }
    let (declared_in, declared) = &program.declared;
    let start = tree
        .iter()
        .find(|(name, _)| name == declared_in)
        .and_then(|(_, text)| text.find(declared.as_str()))
        .expect("the bindings are in their file");
    let declared = start..start + declared.len();
    let patterns = names_of(route, reads)
        .filter(|&(_, form, _)| FORMS[form].2 != By::Itself)
        .count();
    let holder = tree.iter().position(|(name, _)| match route.is_here() {
        true => *name == "Probe.fs",
        false => *name == "Holder.fs",
    });
    let unsettled = proj
        .file(holder.expect("the bindings are in a file"))
        .opaque_binders();
    if unsettled.len() < patterns {
        failures.push(format!(
            "{label}: the walk settles {} of {patterns} patterns' names",
            patterns - unsettled.len()
        ));
    }
    let theirs = &of(last).uses;
    let mut committed = 0;
    for used in &program.uses {
        let (form, _, by) = FORMS[used.form];
        let case = format!(
            "{label}: `{}` as {:?}, of `{}`",
            used.path,
            used.as_,
            form.replace('\n', " ")
        );
        let mut spans: Vec<(usize, usize)> = Vec::new();
        let mut at = used.at;
        for segment in used.path.split('.') {
            spans.push((at, at + segment.len()));
            at += segment.len() + 1;
        }
        // FCS records a qualified name over its whole path, and we may record it
        // over the last name alone.
        let fcs_over = |from: usize, to: usize| {
            theirs
                .iter()
                .find(|u| (u.start, u.end) == (from, to))
                .or_else(|| theirs.iter().find(|u| (u.start, u.end) == (used.at, to)))
        };
        let the_name = spans[used.depth - 1];
        let reading = fcs_over(used.at, the_name.1);
        let reads_the_binding = reading.and_then(|u| u.decl.as_ref()).is_some_and(|decl| {
            decl.file.file_name().is_some_and(|n| n == *declared_in)
                && declared.contains(&decl.start)
        });
        let mut answered = false;
        for (i, &(from, _)) in spans.iter().enumerate() {
            for &(_, to) in &spans[i..] {
                let range = TextRange::new((from as u32).into(), (to as u32).into());
                let Some(res) = proj
                    .file(last)
                    .resolution_at(range)
                    .filter(|r| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved))
                else {
                    continue;
                };
                // The module that a use names is not the question.
                if to < the_name.0 {
                    continue;
                }
                committed += 1;
                answered |= to == the_name.1;
                let u = fcs_over(from, to);
                if !u.is_some_and(|u| agrees(env, &proj, &paths, last, res, u)) {
                    failures.push(format!(
                        "{case}: we commit {res:?} at {:?}, FCS reads {}, and the name as {}",
                        &tree[last].1[from..to],
                        render_fcs(u),
                        render_fcs(reading)
                    ));
                }
            }
        }
        let within_reach = by != By::APrivatePattern || route == Route::InPlace;
        let is_bound = reads == Reads::AValue || by == By::Itself;
        let should_read_the_binding = match used.as_ {
            As::Other => true,
            // A union case alone comes between a pattern and a literal.
            As::Pattern => {
                by == By::ALiteralsPattern
                    && rival != Rival::NamespaceCasesAfterwards
                    && (rival != Rival::CasesBelow || route != Route::InPlace)
            }
            As::Value | As::Head | As::CasesType => {
                is_bound && within_reach && route.bindings_win(rival)
            }
            // FCS looks for a value there before it looks for a case, and may
            // record either.
            As::CasesTypeInAPattern => reads_the_binding,
        };
        if should_read_the_binding != reads_the_binding {
            failures.push(format!("{case}: FCS reads {}", render_fcs(reading)));
        }
        // What the walk has a binder for.
        let is_known = match used.as_ {
            As::Other => true,
            As::Value if should_read_the_binding => {
                by == By::Itself || route == Route::OpenedWithASignature
            }
            // The rival, where that has values or cases of the names. The walk does
            // not look past a name that is out of reach at the end of a path, or
            // that a signature leaves out, and never past one it cannot settle. Nor
            // does it order the namespace's own case after such a name.
            As::Value => {
                let has_none = [
                    Rival::Nothing,
                    Rival::Modules,
                    Rival::Unions,
                    Rival::UnionsBelow,
                    Rival::UnionsOnBothSides,
                ];
                let looks_past = within_reach
                    || !matches!(route, Route::Qualified | Route::OpenedWithASignature);
                let is_ordered = by == By::Itself || rival != Rival::NamespaceCasesAfterwards;
                !has_none.contains(&rival)
                    && looks_past
                    && is_ordered
                    && (is_bound || !route.bindings_win(rival))
            }
            As::Head | As::Pattern | As::CasesType | As::CasesTypeInAPattern => false,
        };
        if is_known && route.is_answered(rival, headerless) && !answered {
            failures.push(format!("{case}: declined, where the walk has the binder"));
        }
    }
    (failures, committed)
}

#[test]
fn a_use_of_a_pattern_bound_capital_is_that_value_or_declined() {
    let env = env_of(&[&ensure_fsharp_core_dll(), &ensure_system_runtime_dll()]);
    let mut programs = Vec::new();
    for route in Route::ALL {
        for &rival in route.rivals() {
            for reads in [Reads::AValue, Reads::ACase] {
                // The signature would declare values the module does not have.
                if reads == Reads::ACase && route == Route::OpenedWithASignature {
                    continue;
                }
                programs.push(program(route, rival, reads, false));
                if route.is_here() {
                    programs.push(program(route, rival, reads, true));
                }
            }
        }
    }
    let graded = par_map(programs.len(), |i| grade(&programs[i], &env));
    let committed: usize = graded.iter().map(|(_, committed)| committed).sum();
    let failures: Vec<String> = graded.into_iter().flat_map(|(f, _)| f).collect();
    eprintln!(
        "pattern_bound_capitals: {} programs, {} uses, {committed} commits",
        programs.len(),
        programs.iter().map(|p| p.uses.len()).sum::<usize>()
    );
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
