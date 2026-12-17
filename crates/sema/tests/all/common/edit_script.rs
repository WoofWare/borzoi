//! Generated multi-file projects and the edit scripts run over them: the
//! scenarios the incremental folds' differentials share
//! (`resolve_incremental_diff.rs`, `infer_incremental_diff.rs`).
//!
//! A project is a manipulable model ([`File`], [`Decl`], [`Body`]) rendered
//! to F# source. Every choice is read off a number tape ([`generate`]), so
//! proptest's shrinking of the tape simplifies a scenario without ever
//! producing unparseable source.
//!
//! The edits cover two kinds of change, which the incremental folds must
//! tell apart: ones that change a file's exports (an added or removed
//! declaration, an attribute, an `[<AutoOpen>]` module), and ones that leave
//! the exports as they were while changing what a later file reads through
//! them — a body whose type changes (`1` to `"s"` to `fun q -> q`), a union
//! case gaining a payload, a record made generic. Among the second kind, an
//! abbreviation's target switches between attribute types
//! ([`Decl::Abbrev`], [`AbbrevTarget`]), which changes whether a later file's
//! `[<AutoOpen>]` is taken at its word, and so what the value read bare
//! after that file's auto-open module names, or whether a later file's
//! attributed record may be a struct.
//!
//! A file's header form ([`Header`]) is edited too: named module, named
//! namespace, `namespace global`, or none. A declaration-free file
//! contributes the same surface headerless and under `namespace global`, so
//! between those two forms only what the fold reads of the Compile slot
//! (the implicit module a headerless file opens) tells the edit apart. File
//! `uid` sits at [`source_path`]`(uid)`, so its headerless form's implicit
//! module is `M{uid}`, the name every other form declares and every
//! cross-file reference spells.
//!
//! An implementation may have a signature ([`Item::Sig`]) at `M{uid}.fsi`,
//! the Compile item right before it, rendered from the implementation's
//! declarations so that the two agree. Its edits hide or expose a
//! declaration, rotate the order of what it shows, add or remove blank
//! lines before what it shows, switch its header between the
//! implementation's module and another one, and add or drop a trailing
//! `open`, which changes the names the signature may expose and nothing it
//! declares ([`Signature::trailing_open`]). A file may extend
//! `System.String` ([`Decl::Extension`]), and edits add, remove and rename
//! those members, or swap which of two is static, in the implementation and
//! so in the signature, or hide and expose them in the signature alone; a
//! body may call a `string` method of one of their names
//! ([`Body::ExtCall`]).
//!
//! A file may hold a plain nested module ([`Decl::Module`]), which an edit
//! renames after another file's union type, or back. A later file may read
//! a case through its union's name, `U{id}.A{id}`, after opening the
//! union's file ([`Body::OpenedCase`]): a module of the head's name
//! anywhere in an earlier file is a namesake that reading must reckon with.

use std::path::{Path, PathBuf};

use borzoi_cst::parser::{parse, parse_sig};
use borzoi_cst::syntax::{AstNode, ImplFile, SigFile};
use borzoi_sema::{SourceFile, SyntaxRecovery};

// ============================================================================
// Parse helper
// ============================================================================

/// Parse a generated source file to an [`ImplFile`], asserting it is parse-clean
/// — the generator only emits well-formed F#, so a parse error is a generator
/// bug, not a case we want to fold.
pub fn impl_file(src: &str) -> ImplFile {
    let p = parse(src);
    assert!(
        p.errors.is_empty(),
        "generator emitted un-parseable source:\n{src}\nerrors: {:?}",
        p.errors
    );
    ImplFile::cast(p.root).expect("impl file")
}

/// Parse a generated Compile item at `path`, as a signature when it is a
/// `.fsi`, asserting it is parse-clean, as [`impl_file`] does.
pub fn parse_item(path: &Path, src: &str) -> (SourceFile, SyntaxRecovery) {
    let signature = path.extension().is_some_and(|e| e == "fsi");
    let p = if signature {
        parse_sig(src)
    } else {
        parse(src)
    };
    assert!(
        p.errors.is_empty(),
        "generator emitted un-parseable source at {}:\n{src}\nerrors: {:?}",
        path.display(),
        p.errors
    );
    let recovery = SyntaxRecovery::of(&p);
    let file = if signature {
        SourceFile::Sig(SigFile::cast(p.root).expect("signature file"))
    } else {
        SourceFile::Impl(ImplFile::cast(p.root).expect("impl file"))
    };
    (file, recovery)
}

// ============================================================================
// Project model — a manipulable AST rendered to F# source
// ============================================================================

/// The right-hand side of a value/function binding.
#[derive(Clone, PartialEq)]
pub enum Body {
    /// A literal — `1`. Edits bump it to perturb a body without touching exports.
    Lit(u32),
    /// A cross-file reference `M{file}.{name}` to an earlier file's value. May
    /// dangle after an edit removes the target's export; both folds see the same
    /// dangling reference, so the equality still holds — and the incremental fold
    /// must recompute the referrer, which is the point.
    Ref { file: u32, name: String },
    /// `(let z = {n} in z)` — a body that binds a local, so editing between it
    /// and a literal renumbers every def after it in the file, the types
    /// declared later included, while leaving the exports as they were.
    LetIn(u32),
    /// A body of another type, by [`OTHER_SHAPES`] index: editing between it
    /// and a literal changes the type the binder publishes while leaving the
    /// exports as they were.
    Other(u32),
    /// `M{file}.A{id}` — a case of an earlier file's union, typed by what
    /// that file publishes for the case.
    Case { file: u32, id: u32 },
    /// `px.F{id}` in a function whose parameter is annotated `R{id}`: a field
    /// read of an earlier file's record, typed by what that file publishes
    /// for the record. Anywhere else it is a bare `px` (a function) or `0`.
    Field,
    /// `"s".{name}()`, a call of the `string` method [`EXT_NAMES`] names by
    /// index, the name an extension member ([`Decl::Extension`]) may have.
    ExtCall(u32),
    /// `U{id}.A{id}`, a case of file `file`'s union qualified by the
    /// union's name, which the declaration it is the body of follows
    /// `open M{file}` with ([`Body::open_line`]). A nested module named
    /// `U{id}` ([`Decl::Module`]) in any file before the reader is a
    /// namesake of the head.
    OpenedCase { file: u32, id: u32 },
}

impl Body {
    /// The `open` a declaration with this body writes before itself.
    fn open_line(&self) -> Option<String> {
        match self {
            Body::OpenedCase { file, .. } => Some(format!("open M{file}\n")),
            Body::Lit(_)
            | Body::Ref { .. }
            | Body::LetIn(_)
            | Body::Other(_)
            | Body::Case { .. }
            | Body::Field
            | Body::ExtCall(_) => None,
        }
    }
}

/// The names an extension member ([`Decl::Extension`]) and a call of one
/// ([`Body::ExtCall`]) draw from: methods `string` declares with no
/// argument, so the call is well-typed with no extension in scope.
pub const EXT_NAMES: &[&str] = &["Trim", "ToUpper", "ToLower"];

/// The bodies [`Body::Other`] renders: each a value of its own type, a
/// generic one among them.
pub const OTHER_SHAPES: &[&str] = &[
    "\"s\"",
    "true",
    "1.0",
    "(1, \"a\")",
    "fun (q: int) -> q",
    "fun q -> q",
    "None",
];

/// The type a signature writes for each of [`OTHER_SHAPES`].
const OTHER_TYPES: &[&str] = &[
    "string",
    "bool",
    "float",
    "int * string",
    "int -> int",
    "'a -> 'a",
    "'a option",
];

/// The type of a value whose body is `body`, as a signature writes it, or
/// `None` where it depends on another file (which the signature then leaves
/// out).
fn value_type(body: &Body) -> Option<&'static str> {
    match body {
        Body::Lit(_) | Body::LetIn(_) | Body::Field => Some("int"),
        Body::Other(n) => Some(OTHER_TYPES[*n as usize % OTHER_TYPES.len()]),
        Body::ExtCall(_) => Some("string"),
        Body::Ref { .. } | Body::Case { .. } | Body::OpenedCase { .. } => None,
    }
}

/// The type of `let {name} px = {body}`, as a signature writes it, or `None`
/// where it depends on another file.
fn function_type(param: Option<u32>, body: &Body) -> Option<String> {
    match (param, body) {
        (Some(_), _) => None,
        (None, Body::Field) => Some("'p -> 'p".to_string()),
        (None, body) => value_type(body).map(|ty| format!("'p -> {ty}")),
    }
}

#[derive(Clone, PartialEq)]
pub enum Decl {
    /// `let {name} = {body}`, optionally attributed (`[<System.Obsolete>]`). The
    /// attribute flips the file's extension-source signal *without* changing its
    /// exports — the case `FileSurface::same_contribution` covers through
    /// `extends_wholesale`, beside the exports.
    Val {
        name: String,
        attr: bool,
        body: Body,
    },
    /// `let {name} px = {body}` — a curried function export; `param` annotates
    /// `px` with an earlier file's record `R{param}`, a type-position use of an
    /// earlier file's type.
    Func {
        name: String,
        param: Option<u32>,
        body: Body,
    },
    /// `type R{id} = { F{id} : int }` — a record type, declared at namespace
    /// level after the module in a namespace file, so the defs of every body
    /// before it number ahead of it. Edits make it generic or `private`, which
    /// leaves its exported path as it was and changes what a later file's use
    /// of it resolves to. With `attributed` it carries `[<CLIMutable>]`, an
    /// attribute that is `[<Struct>]` only when an earlier file may alias
    /// `StructAttribute` ([`AbbrevTarget::Struct`]): whether that may be so
    /// decides whether the record keeps its name out of the unqualified slot.
    Record {
        id: u32,
        generic: bool,
        private: bool,
        attributed: bool,
    },
    /// `type U{id} = A{id} | B{id}` — a union type plus its two constructor
    /// cases, exercising the type / qualified-case export channels. With
    /// `payload`, `A{id}` carries an `int`: the case exports are the same,
    /// what a later use of `A{id}` is typed as is not.
    Union { id: u32, payload: bool },
    /// `type System.String with member s.{name}() = 1` (or a `static
    /// member`), an optional extension named by its [`EXT_NAMES`] index.
    /// `id` is its identity across a rename, and what a signature hides it
    /// by (`X{id}`). The generator keeps a file's names distinct.
    Extension { id: u32, name: u32, is_static: bool },
    /// `type T{id} = {target}`, an abbreviation of an attribute type
    /// ([`AbbrevTarget`]). Edits switch the target, which leaves the type's
    /// path and arity as they were.
    Abbrev { id: u32, target: AbbrevTarget },
    /// `module {name} =` holding `let inner = 0`, a plain nested module,
    /// named `N{id}` or, with `named_after`, `U{k}`: the name of union `k`
    /// of another file (or of no union, once an edit removes it). Edits
    /// rename it between those names, which in a headerless file changes
    /// only the module names the file declares, and a later `U{k}.A{k}`
    /// ([`Body::OpenedCase`]) reads that. The
    /// generator keeps the names distinct but for this one collision, by
    /// design: union ids are unique across the project ([`Names::union`]),
    /// so `U{k}` names exactly one union type; a module never takes the name
    /// of a union of its own file, so no scope holds both; and no two
    /// modules of a file share a name. A signature leaves the module out.
    Module { id: u32, named_after: Option<u32> },
}

/// The attribute type a [`Decl::Abbrev`] abbreviates, each of which tells a
/// later file something different about the attributes it writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbbrevTarget {
    /// `System.ObsoleteAttribute`: an alias of no attribute whose written
    /// name the resolver trusts.
    Obsolete,
    /// `AutoOpenAttribute`: the file may alias `[<AutoOpen>]`, so no written
    /// attribute name in it or a later file is taken at its word.
    AutoOpen,
    /// `Microsoft.FSharp.Core.StructAttribute`: the file may alias
    /// `[<Struct>]`, so any attribute in it or a later file may be one, and
    /// an attributed record ([`Decl::Record`]) may be a struct. Written as a
    /// qualified path, as [`Self::Obsolete`] is: a switch between the two then
    /// changes nothing else the file contributes, where a bare
    /// `StructAttribute` changes more, and so is never compared on the alias
    /// alone.
    Struct,
}

/// Every [`AbbrevTarget`], the domain an abbreviation draws its target from.
pub const ABBREV_TARGETS: [AbbrevTarget; 3] = [
    AbbrevTarget::Obsolete,
    AbbrevTarget::AutoOpen,
    AbbrevTarget::Struct,
];

impl Decl {
    /// The name a [`Signature`] hides the declaration by.
    pub fn key(&self) -> String {
        match self {
            Decl::Val { name, .. } | Decl::Func { name, .. } => name.clone(),
            Decl::Record { id, .. } => format!("R{id}"),
            Decl::Union { id, .. } => format!("U{id}"),
            Decl::Extension { id, .. } => format!("X{id}"),
            Decl::Abbrev { id, .. } => format!("T{id}"),
            Decl::Module { id, .. } => format!("N{id}"),
        }
    }

    /// What a signature writes for the declaration, unindented, or `None`
    /// when it cannot (a type that depends on another file, a `private`
    /// record), so that every signature agrees with its implementation.
    fn signature_text(&self) -> Option<String> {
        match self {
            Decl::Val { name, body, .. } => {
                value_type(body).map(|ty| format!("val {name} : {ty}\n"))
            }
            Decl::Func { name, param, body } => {
                function_type(*param, body).map(|ty| format!("val {name} : {ty}\n"))
            }
            Decl::Record { private: true, .. } => None,
            Decl::Record {
                id,
                generic,
                attributed,
                ..
            } => Some(record_text(*id, *generic, false, *attributed)),
            Decl::Union { id, payload } => {
                let of = if *payload { " of int" } else { "" };
                Some(format!("type U{id} = A{id}{of} | B{id}\n"))
            }
            Decl::Extension {
                name, is_static, ..
            } => {
                let modifier = if *is_static { "static " } else { "" };
                Some(format!(
                    "type System.String with\n    {modifier}member {} : unit -> int\n",
                    ext_name(*name)
                ))
            }
            Decl::Abbrev { id, target } => Some(abbrev_text(*id, *target)),
            Decl::Module { .. } => None,
        }
    }
}

/// The name [`Decl::Module`] is written with.
fn module_name(id: u32, named_after: Option<u32>) -> String {
    match named_after {
        Some(k) => format!("U{k}"),
        None => format!("N{id}"),
    }
}

/// The text of [`Decl::Record`], unindented: with `private` false, the same
/// in a signature.
fn record_text(id: u32, generic: bool, private: bool, attributed: bool) -> String {
    let attribute = if attributed { "[<CLIMutable>]\n" } else { "" };
    let access = if private { "private " } else { "" };
    if generic {
        format!("{attribute}type {access}R{id}<'a> = {{ F{id} : 'a }}\n")
    } else {
        format!("{attribute}type {access}R{id} = {{ F{id} : int }}\n")
    }
}

/// The text of [`Decl::Abbrev`], unindented: the same in a signature.
fn abbrev_text(id: u32, target: AbbrevTarget) -> String {
    let target = match target {
        AbbrevTarget::Obsolete => "System.ObsoleteAttribute",
        AbbrevTarget::AutoOpen => "AutoOpenAttribute",
        AbbrevTarget::Struct => "Microsoft.FSharp.Core.StructAttribute",
    };
    format!("type T{id} = {target}\n")
}

/// The [`EXT_NAMES`] entry `index` names.
pub fn ext_name(index: u32) -> &'static str {
    EXT_NAMES[index as usize % EXT_NAMES.len()]
}

/// How a file's top level is introduced.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Header {
    /// `module M{uid}`.
    Module,
    /// `namespace Lib` holding `module M{uid} =`: a later namespace file sees
    /// its records bare, through the enclosing namespace.
    Namespace,
    /// `namespace global` holding `module M{uid} =`.
    GlobalNamespace,
    /// No header: the declarations live in the implicit module the file's
    /// path names, `M{uid}` at [`source_path`].
    Headerless,
}

/// Every [`Header`], the domain a header edit draws from.
pub const HEADERS: [Header; 4] = [
    Header::Module,
    Header::Namespace,
    Header::GlobalNamespace,
    Header::Headerless,
];

/// Where file `uid` sits in a generated project, which names a headerless
/// file's implicit module `M{uid}`.
pub fn source_path(uid: usize) -> PathBuf {
    PathBuf::from(format!("/p/M{uid}.fs"))
}

/// The paths of a project of `n` implementation files, in Compile order.
pub fn source_paths(n: usize) -> Vec<PathBuf> {
    (0..n).map(source_path).collect()
}

/// The paths of a generated project's Compile items: file `uid` at
/// [`source_path`]`(uid)`, its signature beside it as `M{uid}.fsi`.
pub fn item_paths(items: &[Item]) -> Vec<PathBuf> {
    items
        .iter()
        .map(|item| match item {
            Item::Impl(file) => source_path(file.uid as usize),
            Item::Sig(sig) => PathBuf::from(format!("/p/M{}.fsi", sig.uid)),
        })
        .collect()
}

/// One Compile item of a generated project.
#[derive(Clone, PartialEq)]
pub enum Item {
    Impl(File),
    /// The signature of the implementation that is the next item.
    Sig(Signature),
}

impl Item {
    /// The implementation, `None` for a signature.
    pub fn file(&self) -> Option<&File> {
        match self {
            Item::Impl(file) => Some(file),
            Item::Sig(_) => None,
        }
    }
}

/// The implementation files of `items`, in Compile order.
fn files_of(items: &[Item]) -> impl Iterator<Item = &File> {
    items.iter().filter_map(Item::file)
}

/// A signature, `M{uid}.fsi`, of the implementation file `uid` that follows
/// it: what it shows of that file is rendered from the file's declarations
/// ([`Signature::shown`]), so the two agree whatever edits the file.
#[derive(Clone, PartialEq)]
pub struct Signature {
    pub uid: u32,
    /// The [`Decl::key`]s of the declarations it leaves out.
    pub hidden: Vec<String>,
    /// How far its module-level declarations are rotated from the
    /// implementation's order: the same declarations in another order.
    pub rotate: usize,
    /// Blank lines before its first declaration: the same declarations, each
    /// further down.
    pub pad: usize,
    /// Whether its header names the implementation's module, `M{uid}`; if
    /// not it is `module S{uid}`, and pairs with nothing.
    pub paired: bool,
    /// Whether it ends with `open System.Text`, which declares and exposes
    /// nothing but puts [`SCREENED_NAME`] among the names the signature's
    /// screen says it may expose: toggling it changes the screen and nothing
    /// else the signature contributes, which a later file's
    /// `M{uid}.`[`SCREENED_NAME`] reads ([`gen_body`]).
    pub trailing_open: bool,
}

/// The name a signature's trailing `open System.Text`
/// ([`Signature::trailing_open`]) spells and no generated declaration has:
/// a later file's `M{uid}.Text` is withheld from every project and assembly
/// candidate while the signature may expose it.
pub const SCREENED_NAME: &str = "Text";

impl Signature {
    /// The keys of the declarations of `file` it shows, in the order it
    /// writes them; the namespace-level records of a namespace form come
    /// last.
    pub fn shown(&self, file: &File) -> Vec<String> {
        let (module_level, namespace_level) = self.sections(file);
        module_level
            .into_iter()
            .chain(namespace_level)
            .map(|(key, _)| key)
            .collect()
    }

    /// The header form it is written in.
    fn header(&self, file: &File) -> Header {
        if self.paired {
            file.header
        } else {
            Header::Module
        }
    }

    /// What it writes of `file`'s declarations, each with its key: those in
    /// the module, rotated, and those at namespace level.
    #[allow(clippy::type_complexity)]
    fn sections(&self, file: &File) -> (Vec<(String, String)>, Vec<(String, String)>) {
        let records_at_namespace_level = matches!(
            self.header(file),
            Header::Namespace | Header::GlobalNamespace
        );
        let mut module_level = Vec::new();
        let mut namespace_level = Vec::new();
        for decl in &file.decls {
            let key = decl.key();
            if self.hidden.contains(&key) {
                continue;
            }
            let Some(text) = decl.signature_text() else {
                continue;
            };
            if records_at_namespace_level && matches!(decl, Decl::Record { .. }) {
                namespace_level.push((key, text));
            } else {
                module_level.push((key, text));
            }
        }
        if !module_level.is_empty() {
            let k = self.rotate % module_level.len();
            module_level.rotate_left(k);
        }
        (module_level, namespace_level)
    }

    fn render(&self, file: &File) -> String {
        assert_eq!(self.uid, file.uid, "a signature precedes its own file");
        let module = if self.paired {
            format!("M{}", self.uid)
        } else {
            format!("S{}", self.uid)
        };
        let (module_level, namespace_level) = self.sections(file);
        let indent = |text: &str, pad: &str| -> String {
            text.lines().map(|line| format!("{pad}{line}\n")).collect()
        };
        let blank = "\n".repeat(self.pad);
        let auto_open = |pad: &str| {
            if file.auto_open {
                indent(
                    &format!(
                        "[<AutoOpen>]\nmodule Aut{} =\n    val auto : int\nval autoRead : int\n",
                        self.uid
                    ),
                    pad,
                )
            } else {
                String::new()
            }
        };
        let in_namespace = |namespace: &str| {
            if file.declares_nothing() {
                return format!("namespace {namespace}\n");
            }
            let mut out = format!("namespace {namespace}\nmodule {module} =\n{blank}");
            out.push_str("    val anchor : int\n");
            for (_, text) in &module_level {
                out.push_str(&indent(text, "    "));
            }
            out.push_str(&auto_open("    "));
            for (_, text) in &namespace_level {
                out.push_str(text);
            }
            out
        };
        let at_top = |header: String| {
            let mut out = format!("{header}{blank}");
            for (_, text) in &module_level {
                out.push_str(text);
            }
            out.push_str(&auto_open(""));
            out
        };
        let mut out = match self.header(file) {
            Header::Module => at_top(format!("module {module}\n")),
            Header::Namespace => in_namespace("Lib"),
            Header::GlobalNamespace => in_namespace("global"),
            Header::Headerless => at_top(String::new()),
        };
        // Last, so that no position the signature's declarations record
        // moves with it.
        if self.trailing_open {
            out.push_str(&format!("open System.{SCREENED_NAME}\n"));
        }
        out
    }
}

#[derive(Clone, PartialEq)]
pub struct File {
    pub uid: u32,
    /// Whether the file declares a nested `[<AutoOpen>] module Aut{uid}` —
    /// contributes both an exportable auto-open path and the extension signal
    /// — followed by `let autoRead = auto`, which reads the module's value
    /// bare: what that names depends on whether the attribute's written name
    /// is trusted ([`AbbrevTarget::AutoOpen`]).
    pub auto_open: bool,
    pub header: Header,
    pub decls: Vec<Decl>,
}

impl File {
    /// The value/function names this file exports, in order — the pool an edit's
    /// cross-file reference may target.
    fn value_names(&self) -> Vec<String> {
        self.decls
            .iter()
            .filter_map(|d| match d {
                Decl::Val { name, .. } | Decl::Func { name, .. } => Some(name.clone()),
                Decl::Union { .. }
                | Decl::Record { .. }
                | Decl::Extension { .. }
                | Decl::Abbrev { .. }
                | Decl::Module { .. } => None,
            })
            .collect()
    }

    /// Whether the file declares nothing: its text is its header alone.
    pub fn declares_nothing(&self) -> bool {
        self.decls.is_empty() && !self.auto_open
    }

    fn render(&self) -> String {
        // A namespace form wraps the declarations in `module M{uid} =`, which
        // is left out when there are none, so that a declaration-free file is
        // its header alone.
        let in_namespace = |namespace: &str| {
            if self.declares_nothing() {
                format!("namespace {namespace}\n")
            } else {
                format!(
                    "namespace {namespace}\nmodule M{} =\n    let anchor = 0\n",
                    self.uid
                )
            }
        };
        let (mut out, pad) = match self.header {
            Header::Module => (format!("module M{}\n", self.uid), ""),
            Header::Namespace => (in_namespace("Lib"), "    "),
            Header::GlobalNamespace => (in_namespace("global"), "    "),
            Header::Headerless => (String::new(), ""),
        };
        let records_at_namespace_level =
            matches!(self.header, Header::Namespace | Header::GlobalNamespace);
        let mut records = String::new();
        for decl in &self.decls {
            match decl {
                Decl::Val { name, attr, body } => {
                    if let Some(open) = body.open_line() {
                        out.push_str(&format!("{pad}{open}"));
                    }
                    if *attr {
                        out.push_str(&format!("{pad}[<System.Obsolete>]\n"));
                    }
                    out.push_str(&format!("{pad}let {name} = {}\n", render_body(body, None)));
                }
                Decl::Func { name, param, body } => {
                    if let Some(open) = body.open_line() {
                        out.push_str(&format!("{pad}{open}"));
                    }
                    let px = match param {
                        Some(id) => format!("(px : R{id})"),
                        None => "px".to_string(),
                    };
                    out.push_str(&format!(
                        "{pad}let {name} {px} = {}\n",
                        render_body(body, Some(*param))
                    ));
                }
                Decl::Union { id, payload } => {
                    let of = if *payload { " of int" } else { "" };
                    out.push_str(&format!("{pad}type U{id} = A{id}{of} | B{id}\n"));
                }
                Decl::Record {
                    id,
                    generic,
                    private,
                    attributed,
                } => {
                    let record = record_text(*id, *generic, *private, *attributed);
                    if records_at_namespace_level {
                        records.push_str(&record);
                    } else {
                        out.push_str(&record);
                    }
                }
                Decl::Extension {
                    name, is_static, ..
                } => {
                    let member = if *is_static {
                        "static member "
                    } else {
                        "member s."
                    };
                    out.push_str(&format!(
                        "{pad}type System.String with\n{pad}    {member}{}() = 1\n",
                        ext_name(*name)
                    ));
                }
                Decl::Abbrev { id, target } => {
                    out.push_str(&format!("{pad}{}", abbrev_text(*id, *target)));
                }
                Decl::Module { id, named_after } => {
                    out.push_str(&format!(
                        "{pad}module {} =\n{pad}    let inner = 0\n",
                        module_name(*id, *named_after)
                    ));
                }
            }
        }
        if self.auto_open {
            out.push_str(&format!(
                "{pad}[<AutoOpen>]\n{pad}module Aut{} =\n{pad}    let auto = 1\n{pad}let autoRead = auto\n",
                self.uid
            ));
        }
        out.push_str(&records);
        out
    }

    /// The unions this file declares, the pool a later file's case use may
    /// name.
    fn union_ids(&self) -> Vec<u32> {
        self.decls
            .iter()
            .filter_map(|d| match d {
                Decl::Union { id, .. } => Some(*id),
                _ => None,
            })
            .collect()
    }

    /// The unions this file reads a case of through the union's name
    /// ([`Body::OpenedCase`]), the pool a nested module's rename prefers.
    fn opened_case_reads(&self) -> Vec<u32> {
        self.decls
            .iter()
            .filter_map(|d| match d {
                Decl::Val {
                    body: Body::OpenedCase { id, .. },
                    ..
                }
                | Decl::Func {
                    body: Body::OpenedCase { id, .. },
                    ..
                } => Some(*id),
                _ => None,
            })
            .collect()
    }

    /// The records this file declares, the pool a later file's annotation may
    /// name.
    fn record_ids(&self) -> Vec<u32> {
        self.decls
            .iter()
            .filter_map(|d| match d {
                Decl::Record { id, .. } => Some(*id),
                _ => None,
            })
            .collect()
    }
}

/// Render a binding's body. `func` is the parameter annotation of the
/// function the body belongs to, `None` for a value.
fn render_body(body: &Body, func: Option<Option<u32>>) -> String {
    match body {
        Body::Lit(n) => n.to_string(),
        Body::Ref { file, name } => format!("M{file}.{name}"),
        Body::LetIn(n) => format!("(let z = {n} in z)"),
        Body::Other(n) => OTHER_SHAPES[*n as usize % OTHER_SHAPES.len()].to_string(),
        Body::Case { file, id } => format!("M{file}.A{id}"),
        Body::Field => match func {
            Some(Some(id)) => format!("px.F{id}"),
            Some(None) => "px".to_string(),
            None => "0".to_string(),
        },
        Body::ExtCall(n) => format!("\"s\".{}()", ext_name(*n)),
        Body::OpenedCase { id, .. } => format!("U{id}.A{id}"),
    }
}

/// Each Compile item's source. A signature is rendered from the
/// implementation after it.
pub fn render_all(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .enumerate()
        .map(|(i, item)| match item {
            Item::Impl(file) => file.render(),
            Item::Sig(sig) => match items.get(i + 1) {
                Some(Item::Impl(file)) => sig.render(file),
                _ => panic!(
                    "signature M{}.fsi is not followed by its implementation",
                    sig.uid
                ),
            },
        })
        .collect()
}

// ============================================================================
// Tape-driven generator
// ============================================================================

/// A deterministic reader over a random number tape — every choice is derived
/// from it, so shrinking the tape (proptest) monotonically simplifies the
/// generated scenario without ever producing garbage.
struct Tape {
    nums: Vec<u32>,
    pos: usize,
}

impl Tape {
    fn next(&mut self) -> u32 {
        let v = self.nums.get(self.pos).copied().unwrap_or(0);
        self.pos += 1;
        v
    }
    fn choice(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { self.next() as usize % n }
    }
    fn between(&mut self, lo: usize, hi: usize) -> usize {
        lo + self.choice(hi - lo + 1)
    }
    fn flip(&mut self) -> bool {
        self.next().is_multiple_of(2)
    }
}

/// Fresh, globally-unique names so an added declaration is always a distinct
/// export and no within-file collision muddies the exercised channels.
struct Names {
    value: u32,
    union: u32,
}

impl Names {
    fn value(&mut self) -> String {
        let n = self.value;
        self.value += 1;
        format!("v{n}")
    }
    fn func(&mut self) -> String {
        let n = self.value;
        self.value += 1;
        format!("f{n}")
    }
    fn union(&mut self) -> u32 {
        let n = self.union;
        self.union += 1;
        n
    }
}

/// A generated scenario: an initial project and the source snapshots after each
/// edit. Every snapshot has the same Compile items in the same order, each at
/// the same path (the generator holds the item set fixed — the LSP only calls
/// the incremental fold on text-sync, which never changes the Compile order).
pub struct Scenario {
    /// The initial project, as a model a property can edit further.
    pub initial: Vec<Item>,
    /// The project's model at each snapshot, `models[k]` rendering to
    /// `snapshots[k]`.
    pub models: Vec<Vec<Item>>,
    pub snapshots: Vec<Vec<String>>,
    /// Each Compile item's path ([`item_paths`]), the same at every snapshot.
    pub paths: Vec<PathBuf>,
}

/// What a scenario's edits are about, read off its tape's first number: half
/// the scenarios are [`Mix::Declarations`], a quarter each
/// [`Mix::Headers`] and [`Mix::Signatures`]. The events the liveness
/// censuses count (an export whose type changes under a later reader; a
/// declaration-free file changing its header under a later reader) each take
/// several edits to line up, so a scenario draws mostly one mix's edits
/// rather than diluting each with the others'.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mix {
    /// Every file is `module M{uid}` or `namespace Lib`, and edits change
    /// declarations and bodies.
    Declarations,
    /// A file starts in any [`Header`] form, and may hold a nested module
    /// ([`Decl::Module`]); three edits in four change a file's header,
    /// delete all its declarations, add a value reading an earlier file's
    /// module name, or rename a nested module, the rest are
    /// [`Mix::Declarations`]'s; and a body may name a value no file
    /// declares, `M{file}.absent`, or read a case through its union's name
    /// past an `open` ([`Body::OpenedCase`]). Projects are smaller and
    /// scripts longer, so that those edits land on the same file more often.
    Headers,
    /// A file starts in any [`Header`] form, and each has a signature or
    /// not; a file may declare extension members, and a body may call a
    /// method of their names. Three edits in four change what a signature
    /// shows, the order or position of what it shows, whether it pairs or
    /// whether it ends with an `open`, or add, rename or remove an extension
    /// member, or swap which of two is static; the rest are
    /// [`Mix::Declarations`]'s. Projects are smaller and scripts longer, as
    /// for [`Mix::Headers`].
    Signatures,
}

pub fn generate(nums: Vec<u32>) -> Scenario {
    let mut t = Tape { nums, pos: 0 };
    let mut names = Names { value: 0, union: 0 };
    let first = t.next();
    let mix = if first.is_multiple_of(2) {
        Mix::Declarations
    } else if (first / 2).is_multiple_of(2) {
        Mix::Headers
    } else {
        Mix::Signatures
    };
    let n_files = match mix {
        Mix::Declarations => t.between(2, 4),
        Mix::Headers | Mix::Signatures => t.between(2, 3),
    };

    let mut items: Vec<Item> = Vec::with_capacity(2 * n_files);
    for uid in 0..n_files {
        let signed = mix == Mix::Signatures && t.flip();
        let file = initial_file(&mut t, mix, &mut names, uid as u32, &items);
        if signed {
            items.push(Item::Sig(Signature {
                uid: uid as u32,
                hidden: Vec::new(),
                rotate: 0,
                pad: 0,
                paired: true,
                trailing_open: false,
            }));
        }
        items.push(Item::Impl(file));
    }

    let initial = items.clone();
    let paths = item_paths(&items);
    let mut models = vec![items.clone()];
    let mut snapshots = vec![render_all(&items)];
    let n_edits = match mix {
        Mix::Declarations => t.between(1, 6),
        Mix::Headers | Mix::Signatures => t.between(2, 8),
    };
    for _ in 0..n_edits {
        apply_edit(&mut t, mix, &mut names, &mut items);
        models.push(items.clone());
        snapshots.push(render_all(&items));
    }
    Scenario {
        initial,
        models,
        snapshots,
        paths,
    }
}

fn initial_file(t: &mut Tape, mix: Mix, names: &mut Names, uid: u32, earlier: &[Item]) -> File {
    let auto_open = t.flip();
    let header = match mix {
        Mix::Declarations if t.flip() => Header::Namespace,
        Mix::Declarations => Header::Module,
        Mix::Headers | Mix::Signatures => HEADERS[t.choice(HEADERS.len())],
    };
    let n_decls = match mix {
        Mix::Declarations | Mix::Signatures => t.between(0, 3),
        Mix::Headers => t.between(0, 2),
    };
    let mut decls = Vec::with_capacity(n_decls);
    for _ in 0..n_decls {
        let decl = gen_decl(t, mix, names, earlier, &decls);
        decls.push(decl);
    }
    File {
        uid,
        auto_open,
        header,
        decls,
    }
}

fn gen_decl(t: &mut Tape, mix: Mix, names: &mut Names, earlier: &[Item], decls: &[Decl]) -> Decl {
    let arms = match mix {
        Mix::Declarations => 5,
        Mix::Headers | Mix::Signatures => 6,
    };
    match t.choice(arms) {
        0 => Decl::Val {
            name: names.value(),
            attr: t.flip(),
            body: gen_body(t, mix, earlier),
        },
        1 => Decl::Func {
            name: names.func(),
            param: gen_param(t, earlier),
            body: gen_body(t, mix, earlier),
        },
        2 => Decl::Record {
            id: names.union(),
            generic: false,
            private: false,
            attributed: t.flip(),
        },
        3 => Decl::Union {
            id: names.union(),
            payload: t.flip(),
        },
        4 => Decl::Abbrev {
            id: names.union(),
            target: ABBREV_TARGETS[t.choice(ABBREV_TARGETS.len())],
        },
        5 if mix == Mix::Headers => Decl::Module {
            id: names.union(),
            named_after: None,
        },
        _ => gen_extension(t, names, decls).unwrap_or_else(|| Decl::Union {
            id: names.union(),
            payload: t.flip(),
        }),
    }
}

/// The [`EXT_NAMES`] indices no extension member of `decls` has.
fn free_ext_names(decls: &[Decl]) -> Vec<u32> {
    (0..EXT_NAMES.len() as u32)
        .filter(|n| {
            !decls
                .iter()
                .any(|d| matches!(d, Decl::Extension { name, .. } if name == n))
        })
        .collect()
}

/// A new extension member, of a name no member of `decls` has, if one is
/// left: static or not as the tape says, or, beside an earlier member, the
/// opposite of the last one, so that a file of several has both kinds for
/// a swap of their staticness to exchange.
fn gen_extension(t: &mut Tape, names: &mut Names, decls: &[Decl]) -> Option<Decl> {
    let free = free_ext_names(decls);
    let last_static = decls.iter().rev().find_map(|d| match d {
        Decl::Extension { is_static, .. } => Some(*is_static),
        _ => None,
    });
    (!free.is_empty()).then(|| Decl::Extension {
        id: names.union(),
        name: free[t.choice(free.len())],
        is_static: match last_static {
            Some(last) => !last,
            None => t.flip(),
        },
    })
}

/// A function parameter's annotation: an earlier file's record, when there is
/// one and the tape says so.
fn gen_param(t: &mut Tape, earlier: &[Item]) -> Option<u32> {
    let records: Vec<u32> = files_of(earlier).flat_map(File::record_ids).collect();
    (!records.is_empty() && t.flip()).then(|| records[t.choice(records.len())])
}

/// A body: a literal, a value of another type, a field read, or — when an
/// earlier file exports a value or declares a union — a cross-file reference
/// to one (so a later edit to that file's exports, or to the type it publishes
/// for one, changes what this file reads, the situation suffix-reuse must get
/// right). Under [`Mix::Headers`] a reference may also name a value no
/// earlier file declares, `M{file}.absent`, which reads `M{file}` however
/// that file declares it: as a project module, as the implicit module of a
/// headerless file, or not at all; and a case is read, as often as not,
/// through its union's name past an `open` of its file
/// ([`Body::OpenedCase`]). Under [`Mix::Signatures`] it may call a
/// method an extension member may be named ([`Body::ExtCall`]), or name
/// [`SCREENED_NAME`] under an earlier file's module, `M{file}.Text`, which
/// no file declares and which that file's signature may spell
/// ([`Signature::trailing_open`]).
fn gen_body(t: &mut Tape, mix: Mix, earlier: &[Item]) -> Body {
    let targets: Vec<(u32, String)> = files_of(earlier)
        .flat_map(|f| f.value_names().into_iter().map(move |n| (f.uid, n)))
        .collect();
    let cases: Vec<(u32, u32)> = files_of(earlier)
        .flat_map(|f| f.union_ids().into_iter().map(move |id| (f.uid, id)))
        .collect();
    let earlier_uids: Vec<u32> = files_of(earlier).map(|f| f.uid).collect();
    let arms = if mix == Mix::Signatures { 7 } else { 6 };
    match t.choice(arms) {
        0 | 1 if !targets.is_empty() => {
            let (file, name) = targets[t.choice(targets.len())].clone();
            Body::Ref { file, name }
        }
        2 if !cases.is_empty() => {
            let (file, id) = cases[t.choice(cases.len())];
            if mix == Mix::Headers && t.flip() {
                Body::OpenedCase { file, id }
            } else {
                Body::Case { file, id }
            }
        }
        3 => Body::Other(t.choice(OTHER_SHAPES.len()) as u32),
        4 => Body::Field,
        5 if mix == Mix::Headers && !earlier_uids.is_empty() => Body::Ref {
            file: earlier_uids[t.choice(earlier_uids.len())],
            name: "absent".to_string(),
        },
        5 if mix == Mix::Signatures && !earlier_uids.is_empty() => Body::Ref {
            file: earlier_uids[t.choice(earlier_uids.len())],
            name: SCREENED_NAME.to_string(),
        },
        6 => Body::ExtCall(t.choice(EXT_NAMES.len()) as u32),
        _ => Body::Lit(t.choice(4) as u32),
    }
}

/// The implementation file at `items[fi]`.
fn file_at(items: &mut [Item], fi: usize) -> &mut File {
    match &mut items[fi] {
        Item::Impl(file) => file,
        Item::Sig(_) => panic!("item {fi} is a signature"),
    }
}

/// The implementation file at `items[fi]`, and the items before it.
fn split_at_file(items: &mut [Item], fi: usize) -> (&[Item], &mut File) {
    let (earlier, rest) = items.split_at_mut(fi);
    (earlier, file_at(rest, 0))
}

/// The positions of `file`'s declarations that `keep` accepts.
fn decl_positions(file: &File, keep: impl Fn(&Decl) -> bool) -> Vec<usize> {
    file.decls
        .iter()
        .enumerate()
        .filter(|(_, d)| keep(d))
        .map(|(i, _)| i)
        .collect()
}

fn apply_edit(t: &mut Tape, mix: Mix, names: &mut Names, items: &mut [Item]) {
    // An edit to a file lands on the picked item or, for a signature, on the
    // file it precedes.
    let picked = t.choice(items.len());
    let fi = match items[picked] {
        Item::Impl(_) => picked,
        Item::Sig(_) => picked + 1,
    };
    // Arms 0 to 12 are every mix's; 13 to 17, [`Mix::Headers`]'s own; 18 to
    // 26, [`Mix::Signatures`]'s.
    let arm = match mix {
        Mix::Headers if t.choice(4) != 0 => 13 + t.choice(5),
        Mix::Signatures if t.choice(4) != 0 => 18 + t.choice(9),
        Mix::Declarations | Mix::Headers | Mix::Signatures => t.choice(13),
    };
    let signatures: Vec<usize> = (0..items.len())
        .filter(|&i| matches!(items[i], Item::Sig(_)))
        .collect();
    match arm {
        // Replace a body: exports unchanged, resolutions change — the
        // resolver's suffix must stay reusable — and the type the binder
        // publishes may change, which a later file's inference reads.
        0 => {
            let (earlier, f) = split_at_file(items, fi);
            if !f.decls.is_empty() {
                let di = t.choice(f.decls.len());
                match &mut f.decls[di] {
                    Decl::Val { body, .. } | Decl::Func { body, .. } => {
                        let n = t.choice(9) as u32;
                        *body = match t.choice(4) {
                            0 => Body::Lit(n),
                            1 => Body::LetIn(n),
                            2 => Body::Other(n),
                            _ => gen_body(t, mix, earlier),
                        };
                    }
                    Decl::Union { .. }
                    | Decl::Record { .. }
                    | Decl::Extension { .. }
                    | Decl::Abbrev { .. }
                    | Decl::Module { .. } => {}
                }
            }
        }
        // Append a new value export: changes the file's exports (count + names),
        // which must invalidate every later file's reuse.
        1 => {
            file_at(items, fi).decls.push(Decl::Val {
                name: names.value(),
                attr: false,
                body: Body::Lit(1),
            });
        }
        // Remove a declaration: may drop an export a later file references.
        2 => {
            let f = file_at(items, fi);
            if !f.decls.is_empty() {
                let di = t.choice(f.decls.len());
                f.decls.remove(di);
            }
        }
        // Toggle an attribute on a value: flips the extension-source signal while
        // leaving exports byte-identical.
        3 => {
            let f = file_at(items, fi);
            let val_positions = decl_positions(f, |d| matches!(d, Decl::Val { .. }));
            if !val_positions.is_empty() {
                let di = val_positions[t.choice(val_positions.len())];
                if let Decl::Val { attr, .. } = &mut f.decls[di] {
                    *attr = !*attr;
                }
            }
        }
        // Toggle the nested auto-open module: changes both the exportable
        // auto-open paths and the extension signal.
        4 => {
            let f = file_at(items, fi);
            f.auto_open = !f.auto_open;
        }
        // Add a record type: a new type later namespace files may name.
        6 => {
            let attributed = t.flip();
            file_at(items, fi).decls.push(Decl::Record {
                id: names.union(),
                generic: false,
                private: false,
                attributed,
            });
        }
        // Annotate a function's parameter with an earlier file's record, or
        // drop the annotation.
        7 => {
            let (earlier, f) = split_at_file(items, fi);
            let funcs = decl_positions(f, |d| matches!(d, Decl::Func { .. }));
            if !funcs.is_empty() {
                let di = funcs[t.choice(funcs.len())];
                let new_param = gen_param(t, earlier);
                if let Decl::Func { param, .. } = &mut f.decls[di] {
                    *param = new_param;
                }
            }
        }
        // Make a record generic or `private`, or undo it: its exported path is
        // unchanged, what a later use of it names is not.
        8 | 9 => {
            let toggle_generic = t.flip();
            let f = file_at(items, fi);
            let records = decl_positions(f, |d| matches!(d, Decl::Record { .. }));
            if !records.is_empty() {
                let di = records[t.choice(records.len())];
                if let Decl::Record {
                    generic, private, ..
                } = &mut f.decls[di]
                {
                    if toggle_generic {
                        *generic = !*generic;
                    } else {
                        *private = !*private;
                    }
                }
            }
        }
        // Swap two adjacent declarations: the same declarations, in another
        // order.
        10 => {
            let f = file_at(items, fi);
            if f.decls.len() >= 2 {
                let di = t.choice(f.decls.len() - 1);
                f.decls.swap(di, di + 1);
            }
        }
        // Give a union's first case a payload, or take it away: the same case
        // exports, a different type for a later use of the case.
        11 => {
            let f = file_at(items, fi);
            let unions = decl_positions(f, |d| matches!(d, Decl::Union { .. }));
            if !unions.is_empty() {
                let di = unions[t.choice(unions.len())];
                if let Decl::Union { payload, .. } = &mut f.decls[di] {
                    *payload = !*payload;
                }
            }
        }
        // Switch an abbreviation's target to another attribute type: the
        // same type at the same path, with or without a possible alias of
        // `[<AutoOpen>]` or of `[<Struct>]`.
        12 => {
            let f = file_at(items, fi);
            let abbrevs = decl_positions(f, |d| matches!(d, Decl::Abbrev { .. }));
            if !abbrevs.is_empty() {
                let di = abbrevs[t.choice(abbrevs.len())];
                if let Decl::Abbrev { target, .. } = &mut f.decls[di] {
                    let others: Vec<AbbrevTarget> =
                        ABBREV_TARGETS.into_iter().filter(|o| o != target).collect();
                    *target = others[t.choice(others.len())];
                }
            }
        }
        // Change the file's header form, keeping its declarations.
        13 | 14 => {
            let f = file_at(items, fi);
            let others: Vec<Header> = HEADERS.into_iter().filter(|h| *h != f.header).collect();
            f.header = others[t.choice(others.len())];
        }
        // Delete every declaration, leaving the header: a later file's
        // reference into the file now reads only what its header form makes
        // of `M{uid}`.
        15 => {
            let f = file_at(items, fi);
            f.decls.clear();
            f.auto_open = false;
        }
        // Read an earlier file: a value whose body names a value no file
        // declares under its module name, or, as the tape says when an
        // earlier file declares a union, one of its cases through the
        // union's name past an `open` of that file.
        16 => {
            let earlier: Vec<u32> = files_of(&items[..fi]).map(|f| f.uid).collect();
            let cases: Vec<(u32, u32)> = files_of(&items[..fi])
                .flat_map(|f| f.union_ids().into_iter().map(move |id| (f.uid, id)))
                .collect();
            let body = if !cases.is_empty() && t.flip() {
                let (file, id) = cases[t.choice(cases.len())];
                Some(Body::OpenedCase { file, id })
            } else {
                (!earlier.is_empty()).then(|| Body::Ref {
                    file: earlier[t.choice(earlier.len())],
                    name: "absent".to_string(),
                })
            };
            if let Some(body) = body {
                file_at(items, fi).decls.push(Decl::Val {
                    name: names.value(),
                    attr: false,
                    body,
                });
            }
        }
        // Rename one of the project's nested modules after a union of
        // another file, one a later file reads through its name if there is
        // such, or back to its own name: in a headerless file, only the
        // module names the file declares change. The new name is one no
        // other module of the file has ([`Decl::Module`]).
        17 => {
            let modules: Vec<(usize, usize)> = (0..items.len())
                .filter_map(|i| items[i].file().map(|f| (i, f)))
                .flat_map(|(i, f)| {
                    decl_positions(f, |d| matches!(d, Decl::Module { .. }))
                        .into_iter()
                        .map(move |di| (i, di))
                })
                .collect();
            if !modules.is_empty() {
                let (mi, di) = modules[t.choice(modules.len())];
                let unions: Vec<u32> = items
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| i != mi)
                    .filter_map(|(_, item)| item.file())
                    .flat_map(File::union_ids)
                    .collect();
                let read_later: Vec<u32> = files_of(&items[mi + 1..])
                    .flat_map(File::opened_case_reads)
                    .filter(|id| unions.contains(id))
                    .collect();
                let targets = if read_later.is_empty() {
                    unions
                } else {
                    read_later
                };
                let f = file_at(items, mi);
                let Decl::Module { id, .. } = f.decls[di] else {
                    unreachable!("position {di} holds a module")
                };
                let taken: Vec<String> = f
                    .decls
                    .iter()
                    .filter_map(|d| match d {
                        Decl::Module { id, named_after } => Some(module_name(*id, *named_after)),
                        _ => None,
                    })
                    .collect();
                let others: Vec<Option<u32>> = std::iter::once(None)
                    .chain(targets.into_iter().map(Some))
                    .filter(|&n| !taken.contains(&module_name(id, n)))
                    .collect();
                if !others.is_empty() {
                    let new_name = others[t.choice(others.len())];
                    if let Decl::Module { named_after, .. } = &mut f.decls[di] {
                        *named_after = new_name;
                    }
                }
            }
        }
        // Edit a signature alone: hide a declaration it shows or show one it
        // hides, rotate what it shows (the same declarations in another
        // order), move what it shows (one more or fewer blank line before
        // it), pair it with its file or unpair it, or add or drop its
        // trailing `open` (the same declarations, a different screen).
        18..=22 if !signatures.is_empty() => {
            let si = signatures[t.choice(signatures.len())];
            let showable: Vec<String> = match &items[si + 1] {
                Item::Impl(file) => file
                    .decls
                    .iter()
                    .filter(|d| d.signature_text().is_some())
                    .map(Decl::key)
                    .collect(),
                Item::Sig(_) => panic!("a signature precedes its file"),
            };
            let Item::Sig(sig) = &mut items[si] else {
                unreachable!("item {si} is a signature")
            };
            match arm {
                18 => {
                    if !showable.is_empty() {
                        let key = &showable[t.choice(showable.len())];
                        match sig.hidden.iter().position(|h| h == key) {
                            Some(at) => {
                                sig.hidden.remove(at);
                            }
                            None => sig.hidden.push(key.clone()),
                        }
                    }
                }
                19 => sig.rotate += 1,
                20 => sig.pad = (sig.pad + 1) % 3,
                21 => sig.paired = !sig.paired,
                _ => sig.trailing_open = !sig.trailing_open,
            }
        }
        // A signature edit in a project with no signature does nothing.
        18..=22 => {}
        // Add an extension member, of a name the file's others do not have.
        23 => {
            let f = file_at(items, fi);
            if let Some(extension) = gen_extension(t, names, &f.decls) {
                f.decls.push(extension);
            }
        }
        // Rename an extension member to a name the file's others do not
        // have.
        24 => {
            let f = file_at(items, fi);
            let extensions = decl_positions(f, |d| matches!(d, Decl::Extension { .. }));
            let free = free_ext_names(&f.decls);
            if !extensions.is_empty() && !free.is_empty() {
                let di = extensions[t.choice(extensions.len())];
                let new_name = free[t.choice(free.len())];
                if let Decl::Extension { name, .. } = &mut f.decls[di] {
                    *name = new_name;
                }
            }
        }
        // Remove an extension member.
        25 => {
            let f = file_at(items, fi);
            let extensions = decl_positions(f, |d| matches!(d, Decl::Extension { .. }));
            if !extensions.is_empty() {
                let di = extensions[t.choice(extensions.len())];
                f.decls.remove(di);
            }
        }
        // Swap whether two extension members are static, where one is and
        // the other is not: the file's text keeps its tokens.
        26 => {
            let f = file_at(items, fi);
            let statics = decl_positions(f, |d| {
                matches!(
                    d,
                    Decl::Extension {
                        is_static: true,
                        ..
                    }
                )
            });
            let instances = decl_positions(f, |d| {
                matches!(
                    d,
                    Decl::Extension {
                        is_static: false,
                        ..
                    }
                )
            });
            if !statics.is_empty() && !instances.is_empty() {
                let (si, ii) = (
                    statics[t.choice(statics.len())],
                    instances[t.choice(instances.len())],
                );
                for di in [si, ii] {
                    if let Decl::Extension { is_static, .. } = &mut f.decls[di] {
                        *is_static = !*is_static;
                    }
                }
            }
        }
        // Add a union type: new type + case exports.
        _ => file_at(items, fi).decls.push(Decl::Union {
            id: names.union(),
            payload: false,
        }),
    }
}

/// A deterministic reader over the same generator, so a batch run can assert the
/// property is not vacuous: the generated edits must actually drive the reuse
/// machinery (unchanged-prefix *and* export-neutral-suffix reuse), else
/// `incremental ≡ batch` would hold trivially and prove nothing about reuse.
pub fn seeded_tape(seed: u64) -> Vec<u32> {
    // A small splitmix-style PRNG — deterministic (no `rand`), decent spread.
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
    (0..64)
        .map(|_| {
            s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = s;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            ((z ^ (z >> 31)) & 0xFFFF_FFFF) as u32
        })
        .collect()
}
