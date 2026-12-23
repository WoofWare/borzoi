//! Public output model of name resolution. These are the inert result types
//! [`resolve_file`](super::resolve_file) and
//! [`resolve_project`](super::resolve_project) return — [`ResolvedFile`],
//! [`ResolvedProject`], the per-name [`Resolution`], and the cross-file
//! [`ProjectItems`] index threaded through the Compile-order fold — together
//! with the [`ExportedItem`] handles ([`ItemId`]) they index. They carry no
//! resolver state; the walk that produces them lives in the parent
//! [`resolve`](super) module.

use crate::hash::{HashMap, HashSet};
use crate::names::{NameKey, NameTable, PathId, PathKey, PathMap};
use crate::recovery::SyntaxRecovery;
use std::collections::BTreeSet;
use std::sync::Arc;

use borzoi_cst::syntax::{TextRange, TextSize};

use crate::assembly_env::{
    AssemblyEnv, CustomOperationNames, EntityHandle, MemberIndex, UnionCaseIndex,
};
use crate::def::{Def, DefArena, DefId, DefSpace, SemanticClass, SpaceDefs};
use crate::diagnostics::SemaDiagnostic;

use super::contributors::{Contribution, FileContributions};
use super::decl_path::{DeclPath, ExportName};
use super::extension_names::{Damage, ExtensionNames, MarkerQuestion};
use super::path_set::{Extended, PathPrefixes, PathSet};
use super::state::ActivePatternShape;
use super::unknowables::{Unknowable, Unknowables};

/// One export recorded at a qualified path, in the Compile order
/// [`ProjectItems::extend_with`] appends them (file order, then source order
/// within a file) — so the *last* [`ExportRecord`] in a path's history is the
/// source-latest export there.
///
/// Keeping the whole history (rather than a latest-wins id) is what lets a
/// query pick the latest export a reference site can *access*: a public export
/// shadowed at the same path by a later inaccessible `private` redeclaration is
/// still present as an earlier record, so [`ProjectItems::latest_accessible_value`]
/// finds it. `access_root_len` / `is_case` carry the two facts the accessibility
/// and namespace predicates need without a second lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ExportRecord {
    /// The exported binding's project-global handle.
    id: ItemId,
    /// This export's accessibility, as a prefix length of its own qualified path
    /// (see [`ExportedItem::access_root_len`]): `None` = public; `Some(k)` =
    /// accessible only from a site within the `k`-segment prefix of the path.
    access_root_len: Option<usize>,
    /// Whether the export is a **constructor case** (union case / `exception`
    /// constructor / active-pattern case), i.e. live in the constructor (pattern)
    /// namespace. Union/exception cases are *also* values; an active-pattern case
    /// is not (`pattern_only`).
    is_case: bool,
    /// Whether the export is **pattern-namespace-only** — an active-pattern case
    /// (Stage 3a, `docs/export-decl-model-plan.md`). Such a case rides this history
    /// so it inherits the constructor namespace's Compile-order provenance and
    /// accessibility recovery (a plain union case does the same), but a bare use in
    /// *expression* position is FS0039, so every value-namespace query excludes it
    /// ([`ProjectItems::latest_accessible_value`] et al.). `false` for a value or a
    /// value-live union/exception case.
    pattern_only: bool,
    /// The export's [`fold_rank`].
    rank: u8,
    /// Where the declaration sits among its file's declarations
    /// ([`decl_ordinals`]), for a union case declared in the implementation
    /// itself (not a signature-derived identity): the key an `open` orders it
    /// by against a same-named type of its container
    /// ([`ProjectItems::union_case_order`]). `None` for anything else.
    union_case_ordinal: Option<u32>,
}

/// Where a declaration sits in Compile order: its file, then its rank among
/// that file's declarations ([`decl_ordinals`]).
pub(super) type DeclOrder = (usize, u32);

/// Each of `decls`' rank by source position: how many distinct positions
/// precede its own. A rank, not the offset itself, so an edit that moves
/// declarations without reordering them leaves a file's export indices equal
/// and its successors' incremental reuse intact.
///
/// A paired implementation's own declarations and those its slot appends from
/// the signature ([`FileSurface::append_signature_exports`]) hold positions in
/// two files. Every [`DeclPos::Own`] sorts before every
/// [`DeclPos::Signature`], so a file's own declaration is ranked among its
/// own declarations only, and moving the implementation's text cannot
/// renumber them. (A signature-derived decl's rank counts the own positions
/// too; the derivation reads none: it gives such a case no ordinal, and the
/// slot appends no type.)
fn decl_ordinals(decls: &[ExportDecl]) -> Vec<u32> {
    let mut positions: Vec<DeclPos> = decls.iter().map(|d| d.pos).collect();
    positions.sort_unstable();
    positions.dedup();
    decls
        .iter()
        .map(|d| {
            let rank = positions.partition_point(|p| *p < d.pos);
            u32::try_from(rank).expect("declaration count fits in u32")
        })
        .collect()
}

/// Where a member sits in the order an `open` adds a module's contents to the
/// environment. **Not source order**: FCS adds a module's exception
/// definitions, then its tycons with their union cases, then its values
/// (`AddModuleOrNamespaceContentsToNameEnv`), so of several members sharing a
/// name the later *kind* wins, and position decides only within a kind.
///
/// fcs-dump-graded over every ordered pair of same-named members a module can
/// declare (`auto_open_member_sweep`):
///
/// | pair | winner |
/// | --- | --- |
/// | value (a `let`, a literal, an `extern`, an active-pattern case) vs case, exception or type | the value, either order |
/// | union case vs exception | the case, either order |
/// | union case vs constructible type | the later of the two |
///
/// Two values, or two exceptions, of one name in one module do not compile
/// (`FS0037`), so no order within those ranks is claimed beyond source order.
pub(super) fn fold_rank(case: Option<CaseKind>) -> u8 {
    match case {
        Some(CaseKind::Exception) => 0,
        Some(CaseKind::Union { .. } | CaseKind::Enum) => 1,
        None => 2,
    }
}

/// The [`fold_rank`] of an active-pattern case: a value, whose result the
/// pattern table holds.
const ACTIVE_PATTERN_RANK: u8 = 2;

/// One module root a signature file constrains: the module's qualified path
/// and whether the *signature* marks it `[<AutoOpen>]` (conclusion 6 of the
/// probe sweep: the signature's attribute is authoritative).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SigRoot {
    pub(super) path: Vec<String>,
    pub(super) auto_open: bool,
    /// `true` for the **implicit filename module** of a headerless signature
    /// (FCS's `ComputeAnonModuleName`). A paired headerless implementation
    /// publishes no module header of its own (its fragments are anonymous),
    /// yet FCS treats the implicit module as a real, openable module — so
    /// the materialisation ([`FileSurface::append_signature_exports`])
    /// publishes a header decl for such a root at the implementation's slot.
    pub(super) implicit: bool,
}

/// What a `.fsi` signature file contributes to the Compile-order fold in
/// Stage 1 of `docs/fsi-signature-restriction-plan.md`: not exports (Stage 2),
/// but a **screen** — the roots it constrains plus a deliberately
/// over-approximated set of every name it could expose (each non-trivia
/// token's `idText`, plus its ident-shaped pieces). The screen's one job is to
/// keep the fold from committing a *referenced-assembly* member at a path the
/// signature may expose: FCS binds the `.fsi` there (probe: sig-exposed
/// `Shared.shown` with a colliding `RefLib.dll` → the `.fsi`), and Stage 1
/// has no signature identity to commit, so the honest verdict is `Deferred`.
/// A name absent from the whole signature text provably cannot be exposed, so
/// it falls through to the merged assembly exactly as FCS does (probe:
/// hidden `Shared.bar` → the assembly). Over-approximation errs toward
/// deferral — availability, never a wrong commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SigScreen {
    /// The module paths the signature constrains: top-level `module M.N`
    /// headers, and modules declared directly under a `namespace` fragment.
    pub(super) roots: Vec<SigRoot>,
    /// Every name the signature could possibly expose (over-approximate).
    pub(super) names: HashSet<String>,
    /// Paths of `[<AutoOpen>]` modules the signature declares directly under a
    /// `namespace` fragment. Folded (at the paired implementation's slot) into
    /// [`ProjectItems::auto_open_module_paths`] so a later file's `open` of
    /// the namespace sees the auto-open even when only the signature carries
    /// the attribute (conclusion 6).
    pub(super) auto_open_nested: Vec<Vec<String>>,
    /// Paths of containers whose signature declares an `[<AutoOpen>]`
    /// **type**. Opening one publishes that type's static members, which an
    /// abbreviation borrows from the abbreviated type — so the `.fsi` text
    /// does not bound them and the container's hidden-value marker is
    /// [`HiddenNames::Borrowed`]. Collected from the signature because its
    /// attribute is authoritative on its own (fsc-probed: it fires with a
    /// bare implementation type, exactly as for modules — conclusion 6).
    pub(super) auto_open_type_containers: Vec<Vec<String>>,
    /// Qualified paths of **value-namespace members the signature declares
    /// directly under a `namespace` fragment** — union/enum case names and
    /// exception constructors (a `val` cannot sit directly under a
    /// namespace). These are outside every module root, so the root+token
    /// rule cannot see them; yet the signature *exposes* them, so an
    /// assembly reading **at or under** one must defer — FCS binds the
    /// signature's case and member-errors on any residual (probe: sig
    /// `namespace ProbeNs; type Color = Shared` + `RefLib`'s
    /// `ProbeNs.Shared.shown` → FCS binds `Shared` to the `.fsi` case and
    /// reports FS0039 on `shown`; an assembly commit there is wrong).
    pub(super) value_paths: Vec<Vec<String>>,
    /// The **value-namespace** half of the signature's exactly-modelled
    /// surviving surface (Stage 2): every `qualified` path its export list
    /// carries a real identity for (plain `val`s, non-RQA union cases). A
    /// reading landing *exactly* on one of these is exempt from the screen:
    /// the export commits the signature identity (which is what FCS binds),
    /// or — before the paired implementation's slot, where the surface has
    /// not published — falls through to the merged assembly / earlier
    /// project candidate, which is FCS's probed intervening verdict.
    /// Readings that only pass *through* such a path (a longer residual)
    /// keep deferring. Cross-screen scope: see
    /// [`ProjectItems::sig_screened_path`].
    pub(super) exported_value_paths: HashSet<Vec<String>>,
    /// The **type-qualified case** half (`[container.., Type, Case]` — RQA
    /// and non-RQA union cases, enum cases). Exempts only the *case* lookup
    /// ([`ProjectItems::sig_screened_case_path`]): the value-namespace
    /// lookups stay vetoed on such a path, because FCS resolves the
    /// signature's case ahead of a same-path earlier-fragment **value**
    /// (probe: `module T = let CaseC = 0` in an earlier fragment vs a
    /// signatured `[<RequireQualifiedAccess>] type T = CaseC` — `M.T.CaseC`
    /// binds the `.fsi` case), so a value commit there would be wrong.
    pub(super) exported_case_paths: HashSet<Vec<String>>,
    /// The `namespace` fragments the signature declares. A value-space name
    /// directly under one of them can only be a union/enum case or an
    /// exception constructor, and the signature text says exactly which of
    /// those it exposes — so the paired implementation's own dropped
    /// identities there mark nothing hidden
    /// ([`FileExportIndices::derive`]); [`Self::namespace_unexported_names`]
    /// carries what they hide instead.
    pub(super) namespaces: HashSet<Vec<String>>,
    /// The `(namespace, type name)` pairs of every type the signature declares
    /// directly under a namespace that may take FCS's constructor slot —
    /// read from the signature, which is what later files are checked
    /// against even where the implementation disagrees with it.
    pub(super) namespace_slot_type_names: Vec<(Vec<String>, String)>,
    /// The `(namespace, name)` pairs of every **bare** value-space name the
    /// signature may expose directly under a namespace without an exported
    /// identity: a case of an attributed union (whose
    /// `[<RequireQualifiedAccess>]` its written attributes cannot settle), of
    /// a privately represented one, a nullary case spelled as an abbreviation,
    /// an exception constructor, an enum case, a name two declarations share.
    /// Each is known by name, so it shadows by name
    /// ([`ProjectItems::namespace_shadow_names`]) rather than hiding the whole
    /// namespace behind a generation barrier.
    pub(super) namespace_unexported_names: Vec<(Vec<String>, String)>,
    /// Every attribute name the signature writes, as written
    /// ([`super::contributors::attribute_spellings`]) — what decides whether a
    /// referenced assembly's undecoded abbreviation could be one of its
    /// attributes ([`ProjectItems::trusts_attribute_spellings_of`]).
    pub(super) attribute_spellings: HashSet<String>,
}

/// One export the paired signature contributes **at the implementation's
/// Compile slot** (`docs/fsi-signature-restriction-plan.md` Stage 2):
/// everything the materialised [`ExportedItem`] needs except the [`ItemId`],
/// which is assigned only when the implementation's slot is reached (the
/// signature owns no id range). The `def` indexes the **signature slot's**
/// arena — [`FileSurface::append_signature_exports`] wraps it in
/// [`ExportDef::Sig`], so go-to-definition lands on the `.fsi` ident while
/// provenance stays with the implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SigExport {
    /// The exported name (`idText`).
    pub(super) name: ExportName,
    /// Whether [`Self::path`] is also the export's value-namespace path;
    /// `false` for a require-qualified case (reachable only through the
    /// type-qualified index) and a name the signature's container contests.
    pub(super) qualified: bool,
    /// The decl path (container + name) — the materialised [`ExportDecl`]'s
    /// `path`.
    pub(super) path: DeclPath,
    /// The defining ident in the signature slot's arena.
    pub(super) def: DefId,
    /// The export's access root (see [`ExportedItem::access_root_len`]):
    /// `Some(container.len())` for a `val private` — accessible only from
    /// within the declaring module's subtree (FCS-probed: a later fragment
    /// of the same module reads it diagnostics-clean; everywhere else it
    /// behaves as dropped, falling through to an earlier public fragment or
    /// the merged assembly). `Some(parent prefix len)` for any export under
    /// a `module private` header — the whole enclosing container sees it
    /// (FCS-probed: a same-namespace sibling in any file reads it clean).
    /// `None` for the public/`internal` surface.
    pub(super) access_root_len: Option<usize>,
    /// The constructor-case kind, `None` for a plain `val`.
    pub(super) case: Option<CaseKind>,
    /// The case's type-qualified export path, if any.
    pub(super) type_qualified: Option<DeclPath>,
    /// Whether the `val` carried any attribute list (a maybe-`[<Literal>]`,
    /// like [`ExportedItem::attributed`]).
    pub(super) attributed: bool,
    /// For a case, where its signature declares an error-level attribute may
    /// sit ([`ExportedItem::case_attributes`]).
    pub(super) case_attributes: CaseAttributes,
    /// Whether the signature's module header may carry an error-level
    /// attribute ([`ExportedItem::under_attributed_module`]).
    pub(super) under_attributed_module: bool,
    /// Source position of the declaring ident in the `.fsi` (provenance,
    /// like [`ExportDecl::pos`] — note it is a position in the *signature's*
    /// coordinate space).
    pub(super) pos: TextSize,
}

/// A type definition a file declares, as the walk placed it: its def in the
/// file's arena, its full path (namespace or module path, then the type's
/// name), its generic arity, and how far its accessibility reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DeclaredType {
    pub(super) def: DefId,
    pub(super) path: Vec<String>,
    pub(super) arity: usize,
    /// `Some(n)` when a `private` — the type's own, or an enclosing
    /// module's — confines it to code under `path[..n]`; `None` when public
    /// or `internal`. FCS's lookup skips a type a use cannot access (probed:
    /// a later file binds FSharp.Core's `string` past a private `string` in
    /// another module), and binds one it can (a later file of the same
    /// namespace binds that namespace's private `string`).
    pub(super) access_root: Option<usize>,
}

/// The simple names of the types an implementation file declares, as the
/// fold adds them to [`ProjectItems::project_type_simple_names`]: the last
/// segment of each of its placed declarations that is a type, and each name
/// it declares unplaced.
pub(super) fn own_type_simple_names(
    placed_decls: &[PlacedDecl],
    unplaced_types: &HashMap<String, usize>,
) -> HashSet<String> {
    placed_decls
        .iter()
        .filter_map(PlacedDecl::as_type)
        .map(|t| t.path.last().expect("a placed type has a name").clone())
        .chain(unplaced_types.keys().cloned())
        .collect()
}

impl DeclaredType {
    /// What the Compile-order fold gives a later file of this type
    /// ([`LaterFileType`]): everything but the def.
    pub(super) fn for_later_files(&self) -> LaterFileType<'_> {
        LaterFileType {
            path: &self.path,
            arity: self.arity,
            access_root: self.access_root,
        }
    }
}

/// A declaration a file places for later files, by its kind: what a later
/// file's [`Resolution::EarlierFileDecl`] names by its position in
/// [`FileSurface::placed_decls`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PlacedDecl {
    /// A type definition.
    Type(DeclaredType),
    /// A named module ([`DefKind::Module`](crate::DefKind::Module)) with a
    /// real path: its def in the file's arena and its full path.
    Module { def: DefId, path: Vec<String> },
}

impl PlacedDecl {
    /// The declaration's def in its file's arena.
    pub(super) fn def(&self) -> DefId {
        match self {
            PlacedDecl::Type(t) => t.def,
            PlacedDecl::Module { def, .. } => *def,
        }
    }

    /// The type this declaration is, when it is one.
    pub(super) fn as_type(&self) -> Option<&DeclaredType> {
        match self {
            PlacedDecl::Type(t) => Some(t),
            PlacedDecl::Module { .. } => None,
        }
    }
}

/// What [`ProjectItems::extend_with`] copies of a placed [`DeclaredType`]
/// into [`ProjectItems::earlier_types`] and
/// [`ProjectItems::earlier_type_arities`]: its path, arity and access root.
/// Not its def, which a later file reaches through the declaring file's
/// position ([`Resolution::EarlierFileDecl`]), and which an edit elsewhere in
/// the file renumbers.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct LaterFileType<'a> {
    path: &'a [String],
    arity: usize,
    access_root: Option<usize>,
}

/// What a later file reads of one placed declaration: a type's
/// [`LaterFileType`], or a module's path.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum LaterFileDecl<'a> {
    Type(LaterFileType<'a>),
    Module(&'a [String]),
}

/// A file's placed declarations ([`FileSurface::placed_decls`]) seen only
/// as what later files read of them ([`LaterFileDecl`]), in walk
/// order: [`Self::iter`] is the one way to read them, and equality is
/// equality of what it yields, so a declaration's def is neither read nor
/// compared through this.
#[derive(Clone, Copy)]
pub(super) struct LaterFileDecls<'a>(&'a [PlacedDecl]);

impl<'a> LaterFileDecls<'a> {
    /// What later files read of each placed declaration, in walk order,
    /// with its position among them: the `index` a later file's
    /// [`Resolution::EarlierFileDecl`] names it by.
    fn iter(self) -> impl Iterator<Item = (u32, LaterFileDecl<'a>)> {
        self.0.iter().enumerate().map(|(index, decl)| {
            let index = u32::try_from(index).expect("more than u32::MAX declarations in a file");
            match decl {
                PlacedDecl::Type(t) => (index, LaterFileDecl::Type(t.for_later_files())),
                PlacedDecl::Module { path, .. } => (index, LaterFileDecl::Module(path)),
            }
        })
    }
}

impl PartialEq for LaterFileDecls<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

impl Eq for LaterFileDecls<'_> {}

impl std::fmt::Debug for LaterFileDecls<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// A [`DeclaredType`] of an earlier Compile-order file, with that file's
/// index: the identity a later file's [`Resolution::EarlierFileDecl`] carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EarlierType {
    pub(super) file: usize,
    /// Its position in the file's [`FileSurface::placed_decls`].
    pub(super) index: u32,
    pub(super) path: Vec<String>,
    pub(super) arity: usize,
    /// See [`DeclaredType::access_root`].
    pub(super) access_root: Option<usize>,
}

/// Type declarations by simple name, each with its full path and generic
/// arity.
pub(super) type TypePlaces = HashMap<String, Vec<(Vec<String>, usize)>>;

/// What a later file knows of one earlier type declaration's place and
/// generic arity ([`ProjectItems::earlier_type_arities`]).
#[derive(Debug, Clone)]
pub(super) struct EarlierArity {
    /// Its full path, when the declaring file placed it or its signature
    /// gives it.
    pub(super) path: Option<Vec<String>>,
    /// Its generic arity, when known.
    pub(super) arity: Option<usize>,
    /// It is an implementation a signature screens: the signature's own
    /// declaration of the type, when the fold reads one, is the same type.
    pub(super) screened: bool,
}

/// Exported project items visible to a file from *earlier* in Compile order.
///
/// F# resolution is order-sensitive across files: a file may reference
/// definitions from itself and earlier files only. The Compile-order fold
/// ([`resolve_project`](super::resolve_project)) threads this accumulator through each file —
/// [`resolve_file`](super::resolve_file) consults it for cross-file references and the fold grows it
/// with each file's exports afterwards (`docs/type-checker-plan.md` D2).
///
/// Only *module-qualified* exports are indexed for cross-file lookup: a
/// bare-name cross-file reference is illegal in F# without an `open` (each
/// header-less file is its own implicit module), and `open` resolution is a
/// later slice. So a later file resolves an earlier file's `let` only through a
/// qualified path (`Shared.foo`), keyed here by that dotted name.
#[derive(Debug, Default, Clone)]
pub struct ProjectItems {
    /// Module-qualified export *path* (`["Shared", "foo"]`) → its **full export
    /// history** in Compile order (see [`ExportRecord`]). Keyed by the segment
    /// vector, not a dotted string: a quoted identifier may itself contain a `.`
    /// (`` `B.x` `` is one segment), so joining would conflate `A.``B.x``` with the
    /// genuine path `A.B.x`.
    ///
    /// Every export at a path is kept, not just the source-latest — this replaces
    /// the old latest-wins `by_qualified_path` (value namespace) and `constructors`
    /// (case namespace) maps *and* the `private_value_ids` / `public_value_paths`
    /// collapse-defer stopgaps. A single per-path history, queried by
    /// [`Self::latest_accessible_value`] and, for an `open`, by
    /// [`Self::opened_member`], subsumes all four: because no export is lost to a
    /// same-path shadow, a public export sitting under a later *inaccessible*
    /// `private` redeclaration is still
    /// selectable (the collapse the latest-wins maps could only defer), and the
    /// value/constructor namespaces read the same history through different
    /// predicates.
    pub(super) value_exports: PathMap<Vec<ExportRecord>>,
    /// Member path (container + name) → the Compile-order file of **every**
    /// earlier-file declaration there ([`ExportDecl::member_path`]): values,
    /// union cases with or without `[<RequireQualifiedAccess>]`, exception
    /// constructors, active-pattern cases, possible cases and `extern`s,
    /// accessible or not. Unlike [`Self::value_exports`] it is complete, so
    /// one entry proves the container declares the name once
    /// ([`Resolver::member_declarations`](super::state::Resolver::member_declarations)).
    pub(super) member_decl_files: PathMap<Vec<usize>>,
    /// Declared project *module header* paths (`["Demo"]`, `["Demo", "Calc"]`).
    ///
    /// A project module header and a same-named referenced-assembly *namespace*
    /// **merge** in F# (FCS-verified): a path *under* a project module resolves
    /// in-project only when the module actually provides that member; otherwise
    /// F# falls through to the merged assembly namespace. So a module header
    /// blocks an assembly resolution only when the reference *is* the module
    /// path exactly ([`Self::is_exact_project_module`]) — a proper-prefix match
    /// (`module Demo.Calc` does not export `Answer`, ref `Demo.Calc.Answer`)
    /// falls through to the assembly, because the module does not provide the
    /// tail but the merged namespace might.
    ///
    /// Exported *values* are tracked separately in [`Self::value_exports`]:
    /// a value prefix is genuine member access on a project value, which always
    /// defers ([`Self::is_project_value_prefixed`]) — F# binds the value first,
    /// and member access then needs its type (Phase 3). Pure *namespace*
    /// prefixes (the segments above a module — `Demo` in `module Demo.Other`)
    /// are not recorded at all: namespaces merge wholesale.
    pub(super) module_headers: PathSet,
    /// Qualified paths of *nested* `module X = …` declarations
    /// (`["Demo", "Calc"]`), accumulated across earlier files. Unlike
    /// [`Self::module_headers`], these defer on a **proper prefix** too
    /// ([`Self::is_rooted_at_nested_module`]): sema does not model a nested
    /// module's members yet (parser 8.4 lands only the syntax), so a reference
    /// rooted at one (`Demo.Calc.Answer`) cannot be proven to resolve in-project
    /// — but it must not fall through to a *colliding* referenced-assembly
    /// member either (the `assembly_path_records` soundness tripwire). Deferring
    /// is sound (over-defers an unrelated assembly path that happens to share
    /// the prefix — availability, never a wrong resolution).
    pub(super) nested_module_paths: PathSet,
    /// Paths named by an earlier file's `type … with` **augmentation head**
    /// ([`ExportDeclKind::TypeAugmentation`]) — the value-namespace-only
    /// sibling of [`Self::nested_module_paths`]. See
    /// [`Lexical::augmentation_head_locals`](crate::resolve::lexical::Lexical::augmentation_head_locals):
    /// the head declares no type, so a *type* path rooted at one must resolve
    /// normally, while a *value* path must still defer (the extension's members
    /// join the augmented type's method groups).
    pub(super) augmentation_head_paths: PathSet,
    /// Every earlier-file project **type**'s simple name, from each
    /// implementation's placed and unplaced types ([`own_type_simple_names`],
    /// which equal its syntactic whole-file pre-scan's). The attribute resolution's
    /// cross-file guard (EX-3 §2(d)): a `[<Foo>]` candidate must defer when a
    /// preceding file could declare `type FooAttribute = …` — the tiered walk
    /// does not index bare cross-file project types, so without this set a
    /// cross-file alias would be invisible and the walk would wrongly commit
    /// an assembly type (or "nothing"). Syntactic rather than export-derived
    /// so a headerless file's types count too; over-approximate by design (a
    /// spurious name match only defers).
    pub(super) project_type_simple_names: HashSet<String>,
    /// Every earlier file's type declarations, by simple name
    /// ([`FileSurface::placed_decls`], [`FileSurface::unplaced_types`]): the
    /// placed ones with their file and position, and a
    /// `None` for each the declaring file could not place or whose
    /// implementation a signature screens. What lets a later file prove that
    /// a type an earlier file declares is the **only** project type of its
    /// name ([`Resolver::earlier_file_type`](super::state::Resolver)).
    pub(super) earlier_types: HashMap<String, Vec<Option<EarlierType>>>,
    /// Every earlier file's placed modules ([`PlacedDecl::Module`]), by full
    /// path: each declaring file and the module's position among its placed
    /// declarations, or `None` for a module of an implementation a signature
    /// screens.
    pub(super) earlier_modules: HashMap<Vec<String>, Vec<Option<(usize, u32)>>>,
    /// The declaration path of each earlier file's exported item, by its
    /// handle: what a later file reads a committed item's container from.
    pub(super) item_paths: HashMap<ItemId, PathId>,
    /// Every earlier file's type declarations' generic arities, by simple
    /// name: `Some` for each the declaring file placed, a signature-screened
    /// one included (a signature must declare a type at its
    /// implementation's arity, or hide it), and `None` for each it could not
    /// place. What lets a later file bound the arities FCS weighs a
    /// qualifier's namesakes by
    /// ([`Resolver::lower_arity_namesake_possible`](super::state::Resolver)).
    pub(super) earlier_type_arities: HashMap<String, Vec<EarlierArity>>,
    /// Every earlier-file project **module**'s simple name, from each file's
    /// syntactic whole-file pre-scan
    /// ([`FileSurface::own_module_simple_names`]): a module nested inside a
    /// project `[<AutoOpen>]` module is not indexed for the tiered walk, so
    /// without this set a cross-file one would be invisible to a head asked
    /// by name.
    /// Syntactic rather than export-derived for the same reason as
    /// [`Self::project_type_simple_names`], and over-approximate by design.
    pub(super) project_module_simple_names: HashSet<String>,
    /// Qualified paths of earlier-file **real** nested `module X = …` definitions
    /// — the module-only subset of [`Self::nested_module_paths`], which conflates
    /// every project-introduced name (types, exceptions, module abbreviations,
    /// `extern`s) for the assembly-shadow tripwire. Lets a later file ask "is
    /// there a genuine module at this path?" — a companion submodule can own a
    /// dotted residual itself (FCS resolves `Pal.Color.Red` to a cross-file
    /// submodule's own member, probe CF11), where a type's shadow must not
    /// answer (a type at an open-supplied head is transparent, probes
    /// CF12/CF13).
    pub(super) real_nested_modules: PathSet,
    /// Qualified paths of declared project **namespaces** (`["Outer", "Inner"]`
    /// for `namespace Outer.Inner`), accumulated across files. Lets
    /// [`Resolver::open_interpretations`](super::state::Resolver::open_interpretations) resolve an `open <namespace>`
    /// *relative* to the enclosing namespace — so `open Inner` inside
    /// `namespace Outer` enumerates the cases declared directly under
    /// `Outer.Inner`. (Modules merge with the assembly path; namespaces did not,
    /// until this index.)
    pub(super) namespace_paths: HashSet<Vec<String>>,
    /// Qualified paths of earlier-file modules whose `open` may bring value-space
    /// names we cannot enumerate — aliases, or modules declaring union cases /
    /// exception constructors / active patterns (see
    /// [`Indexes::modules_with_hidden_values`](crate::resolve::indexes::Indexes::modules_with_hidden_values)). A later file's `open M` of one
    /// must bump the open generation so it shadows earlier opens.
    pub(super) modules_with_hidden_values: HashSet<Vec<String>>,
    /// Bare value names a signatured file exposes directly under each
    /// namespace without an exported identity
    /// ([`SigScreen::namespace_unexported_names`]). A fold of the namespace
    /// puts each in scope naming nothing, after everything else it folds, so
    /// it shadows a same-named earlier entry — an implicit FSharp.Core
    /// auto-open's, an assembly half's, another project fragment's — without
    /// a target of its own. Known by name, so unlike a hidden-value marker it
    /// stales nothing else.
    pub(super) namespace_shadow_names: HashMap<Vec<String>, HashSet<String>>,
    /// The namespaces some paired signature folded so far declares
    /// ([`SigScreen::namespaces`]).
    pub(super) signatured_namespaces: HashSet<Vec<String>>,
    /// [`SigScreen::namespace_slot_type_names`] of every paired signature
    /// folded so far, by namespace.
    pub(super) signatured_slot_type_names: HashMap<Vec<String>, HashSet<String>>,
    /// [`AssemblyEnv::core_attribute_aliases`](crate::AssemblyEnv::core_attribute_aliases)
    /// for the env the fold resolves against, set when the fold starts.
    pub(super) assembly_core_attribute_aliases: Arc<crate::assembly_env::CoreAttributeAliases>,
    /// The subset of [`Self::modules_with_hidden_values`] whose markers no
    /// signature bounds — so an `open` of a path marked here must stale its
    /// **own** assembly entries via the generation bump, not just earlier
    /// opens'. Two sources:
    ///
    /// - every marker of a file **without** a paired signature: its
    ///   unenumerable value-space names (an active pattern, an alias
    ///   target, …) have no bound at all;
    /// - a **name-borrowing** marker of a signatured file — today an
    ///   `[<AutoOpen>]` type, whose members an abbreviation borrows from the
    ///   abbreviated type (fsc-probed; see the marker's push site).
    ///
    /// Everything else a *signatured* file marks is bounded by its `.fsi`
    /// text — a value, case or active pattern the signature does not declare
    /// provably cannot be exposed — so the per-name screen demotion at the
    /// open fold ([`ProjectItems::sig_screened_open_name`]) already covers
    /// exactly what those markers fear.
    pub(super) opaque_hidden_value_modules: HashSet<Vec<String>>,
    /// The qualified paths (container + name) of earlier files' possible union
    /// cases the walk does not intern (`type T = X`,
    /// [`ExportDeclKind::OpaqueCase`]): an `open` of the container declines the
    /// name in pattern position, and in expression position too unless the
    /// value is `true`: a value of the name outranks the case there
    /// ([`superseded_by_a_value`]).
    pub(super) opaque_cases: HashMap<Vec<String>, bool>,
    /// Each earlier-file **non-`private`** `[<AutoOpen>]` module *fragment*,
    /// paired with the Compile-order file that declared it, in Compile order —
    /// `private` ones are excluded, since F# does not bring a `private` module
    /// into scope for another file's `open` of its namespace. Opening the
    /// containing namespace also opens a listed module; because sema does not
    /// enumerate their nested types, a bare type name under that namespace may
    /// be shadowed.
    ///
    /// The **file** is the per-fragment auto-open provenance the namespace-fold
    /// reads (Stage 5, `docs/sema-accessibility-collapse-foundation.md`): a
    /// module `A` may have `[<AutoOpen>]` fragments in several files and *plain*
    /// (un-attributed) augmentations in others. Only a member declared in an
    /// `[<AutoOpen>]`-attributed fragment is auto-opened, and it folds at *that
    /// fragment's* file, so an entry here answers "is `(A, file)` an auto-open
    /// fragment?" per member. The same path can therefore appear more than once
    /// here, once per declaring file.
    ///
    /// A `Vec`, not a `HashSet` (codex review of §7's machinery slice): when
    /// two PRECEDING files each declare a same-named-clashing auto-open
    /// submodule of one namespace, which one's value wins the later `open`'s
    /// fold is decided by Compile order (later file wins), and a hash set's
    /// iteration order does not preserve insertion order — it would make the
    /// winner nondeterministic. [`Self::extend_with`] appends in the same
    /// Compile-order loop as every other per-file accumulator.
    pub(super) auto_open_module_paths: Vec<(Vec<String>, usize)>,
    /// What earlier files add to every later file's root scope through routes
    /// the walk does not model ([`FileContributions::root`]).
    pub(super) root_contribution: Contribution,
    /// The names the custom operations earlier files declare may take
    /// ([`FileContributions::custom_operations`]).
    pub(super) custom_operations: CustomOperationNames,
    /// Whether some earlier file declares a type spelled like
    /// `CustomOperationAttribute` or an abbreviation of it
    /// ([`FileContributions::declares_custom_operation_alias`]).
    pub(super) custom_operation_alias_declared: bool,
    /// The names earlier files' type augmentations declare
    /// ([`FileContributions::extension_statics`]).
    pub(super) extension_statics: BTreeSet<String>,
    /// Whether some earlier file declares a type spelled like
    /// `StructAttribute` or `MeasureAttribute` or an abbreviation of one
    /// ([`FileContributions::declares_slot_attribute_alias`]).
    pub(super) slot_attribute_alias_declared: bool,
    /// Whether some file folded so far declares a type spelled like
    /// `[<AutoOpen>]` or `[<RequireQualifiedAccess>]`, or an abbreviation of
    /// one ([`FileSurface::declares_core_attribute_alias`]).
    pub(super) core_attribute_alias_declared: bool,
    /// Per project module, what earlier files' declarations add to an `open`
    /// of it beyond its folded values ([`FileContributions::module_opens`]).
    pub(super) module_open_contributions: HashMap<Vec<String>, super::contributors::Contribution>,
    /// Per namespace, what earlier files' declarations add to an `open` of it
    /// that the namespace fold does not model
    /// ([`FileContributions::namespace_opens`]).
    pub(super) namespace_open_contributions: HashMap<Vec<String>, Contribution>,
    /// The project-global [`ItemId`]s of earlier files' **constructor cases**
    /// (exported non-qualified union / exception constructors —
    /// [`ExportedItem::is_case`]). Lets a later file classify an opened cross-file
    /// [`Resolution::Item`] as a case ([`Resolver::case_classification`](super::state::Resolver::case_classification)) — for
    /// pattern-position resolution and case/module collision soundness.
    pub(super) case_item_ids: HashSet<ItemId>,
    /// The project-global [`ItemId`]s of earlier files' **union** cases whose
    /// union may carry no error-level attribute on itself or any case
    /// ([`ExportedItem::case_attributes`]), of every accessibility and
    /// [`CaseKind::Union`] flavour: the [type-qualified
    /// cases](Self::type_qualified_cases) certain to bind the patterns applied
    /// to them, unlike an enum case (a literal) or an attributed case
    /// ([`Resolver::namesake_declined_case_head_binds`](super::state::Resolver::namesake_declined_case_head_binds)).
    pub(super) plain_union_case_ids: HashSet<ItemId>,
    /// The project-global [`ItemId`]s of earlier files' union, enum and
    /// exception cases that may carry an error-level attribute
    /// ([`ExportedItem::case_attributes`]), with where it may sit.
    pub(super) attributed_case_ids: HashMap<ItemId, CaseAttributes>,
    /// The project-global [`ItemId`]s of earlier files' exports declared
    /// under a module that may carry an error-level attribute
    /// ([`ExportedItem::under_attributed_module`]).
    pub(super) attributed_module_item_ids: HashSet<ItemId>,
    /// The names of earlier files' union cases and exceptions whose use FCS
    /// may reject on account of an error-level attribute, on the case, its
    /// type or an enclosing module ([`Self::attributed_case_ids`],
    /// [`Self::attributed_module_item_ids`]): what a pattern head the walk
    /// did not resolve may be to FCS.
    pub(super) rejecting_case_names: HashSet<String>,
    /// The project-global [`ItemId`]s of earlier files' **attributed**
    /// module-level `let` values ([`ExportedItem::attributed`]) — maybe-literal
    /// constant-pattern contestants. A `[<Literal>]` value enters FCS's pattern
    /// namespace (`ePatItems`) and beats a case, and attribute *identity* is
    /// unverifiable from source, so attribute presence is the sound
    /// over-approximation. Read per id
    /// ([`Self::is_attributed_item`]) to flag opened value entries, and per
    /// module child path ([`Self::module_value_may_be_constant_pattern`]) to
    /// suppress a case an opened module's own maybe-literal would out-fold
    /// (FCS folds a module's vals *after* its tycons).
    pub(super) attributed_value_ids: HashSet<ItemId>,
    /// Each earlier-file case of a union whose representation is `private`, by
    /// handle, to the union's container (see
    /// [`ExportedItem::repr_access_root`]). Read by
    /// [`Resolver::case_usable_here`](super::state::Resolver::case_usable_here).
    pub(super) case_repr_roots: HashMap<ItemId, Vec<String>>,
    /// The recognizer [`ActivePatternShape`] of each earlier-file module-level
    /// **active-pattern case**, keyed by its project-global [`ItemId`] (Stage 3a,
    /// `docs/export-decl-model-plan.md`). AP cases ride [`Self::value_exports`] as
    /// **pattern-only** [`ExportRecord`]s — so they inherit the constructor
    /// namespace's Compile-order provenance and accessibility recovery exactly as a
    /// union case does — and this side map carries the shape a use site needs to
    /// split a parameterized use (`DivBy divisor`) as a same-file one does. Read by
    /// [`Self::active_pattern_shape_of`].
    pub(super) active_pattern_shapes: HashMap<ItemId, ActivePatternShape>,
    /// Each union/enum **case**'s *type-qualified* export path (`["Lib", "Color",
    /// "Red"]` = container + type + case) → its project-global handle. Parallel to
    /// [`Self::value_exports`] (the *value*-namespace history), but keyed by the
    /// path that goes *through the type* — the only way an enum or
    /// `[<RequireQualifiedAccess>]` union case is reachable, and an additional path
    /// for an ordinary union case. Lets [`Resolver::resolve_long_ident`](super::state::Resolver::resolve_long_ident) resolve a
    /// cross-file `Lib.Color.Red` / `open Lib; Color.Red` to the case. A latest-wins
    /// map: a later file shadows an earlier same path.
    pub(super) type_qualified_cases: PathMap<(ItemId, Option<usize>)>,
    /// The keys of [`Self::type_qualified_cases`], as a trie, so a walk can ask
    /// about every way of completing a written path at once
    /// ([`Self::type_qualified_case_prefix_lens`]). Written only beside the
    /// map, by [`Self::extend_with`].
    pub(super) type_qualified_case_paths: PathSet,
    /// Every earlier-file **type definition**'s qualified path (`["A", "Pal",
    /// "Color"]` = container + type name) → whether its **case set is fully
    /// indexed** in [`Self::type_qualified_cases`] (`false` for an abbreviation —
    /// its cases live on a target sema does not chase cross-file — or a bodyless
    /// repr). The cross-file **type index**: unlike [`Self::type_qualified_cases`]
    /// it holds *every* exported type, case-carrying or not, so a later file can
    /// decide whether a cross-file open target's segment names a type at all —
    /// and, when the flag is `true` and the case index is silent, prove the type
    /// owns no such case (see
    /// [`Resolver::open_contests_candidate`](super::state::Resolver::open_contests_candidate)).
    /// A later file shadows an earlier same path (latest wins — a duplicate type
    /// path is FS0037-illegal anyway). Each entry also carries the type's
    /// [`SlotClass`], so a later
    /// file can decide whether `open`ing this type's container EVICTS a
    /// same-named local value from FCS's unqualified slot (probes M20h–M20o).
    ///
    /// Keyed by the env's interned paths, so a probe for an `open`'s prefix
    /// and a head reaches it without building the path
    /// ([`Self::exported_type_by_id`]).
    pub(super) type_paths: PathMap<ExportedTypePath>,
    /// The **signature screens** of earlier `.fsi` files, in Compile order
    /// (`docs/fsi-signature-restriction-plan.md` Stage 1). Each records the
    /// module roots a signature constrains and an over-approximation of every
    /// name the signature could expose. A dropped (signature-hidden) member
    /// falls through to a merged referenced-assembly member (FCS-probed:
    /// `Shared.bar` → the assembly), but a member the signature *may* expose
    /// must not — FCS binds the `.fsi` even when the assembly also provides
    /// the name (probe: `Shared.shown` with a colliding `RefLib` → the
    /// `.fsi`), and Stage 1 has no signature identity to commit, so such a
    /// path defers ([`Self::sig_screened_path`]). Pushed at the signature's
    /// own Compile slot, which over-defers *intervening* files (FCS resolves
    /// those to the assembly — probe; deferral is the sound direction).
    /// Each entry carries the screen and its **materialisation rank** — the
    /// paired implementation's Compile index, where the signature's surface
    /// publishes. Precedence between fragments is materialisation order
    /// (FCS-probed: with `[A.fsi, B.fsi, B.fs, A.fs]` the *A* fragment
    /// contributes last), which a valid interleaving can reverse relative
    /// to signature-slot order — so the cross-screen exemption rule ranks
    /// by this index, never by push order.
    pub(super) sig_screens: Vec<(Arc<SigScreen>, usize)>,
    /// The implicit filename modules of earlier **unpaired headerless**
    /// implementation files (see [`Self::note_implicit_module_shadow`]).
    pub(super) implicit_module_shadows: HashSet<Vec<String>>,
    /// Count of items interned across all earlier files. The next file's items
    /// receive project-global [`ItemId`]s starting here, so handles are unique
    /// across the whole project and a single-file caller (`default()`, count 0)
    /// still numbers its items from zero.
    pub(super) count: u32,
    /// Per-file [`ItemId`] base, in Compile order: `item_file_bases[i]` is
    /// [`Self::count`] *before* file `i`'s exports were folded, so file `i` owns
    /// the half-open id range `[item_file_bases[i], item_file_bases[i + 1])` (the
    /// last file running to [`Self::count`]). The per-name Compile-order
    /// **provenance** the cross-file namespace-straddle fold reads
    /// ([`Self::file_of`]): a name declared at both a namespace's direct tier and
    /// an `[<AutoOpen>]` submodule tier resolves by "latest Compile-order file
    /// wins", which needs each contributing export's declaring file.
    pub(super) item_file_bases: Vec<u32>,
}

impl ProjectItems {
    /// The project-global id the next interned item will receive — the base
    /// from which [`resolve_file`](super::resolve_file) numbers the file it is about to resolve.
    pub(super) fn next_base(&self) -> u32 {
        self.count
    }

    /// The Compile-order index of the file that declared `id` — the file whose
    /// half-open id range contains it (see [`Self::item_file_bases`]).
    /// `partition_point` finds the first base *strictly after* `id`, so
    /// `saturating_sub(1)` is `id`'s owning file. Correct for any id an *earlier*
    /// file exported; an id from the file currently being resolved (not yet
    /// folded) is attributed [`Self::num_files`] by the fold's same-file paths.
    pub(super) fn file_of(&self, id: ItemId) -> usize {
        let idx = u32::try_from(id.index()).expect("item index fits in u32");
        self.item_file_bases
            .partition_point(|&base| base <= idx)
            .saturating_sub(1)
    }

    /// The number of earlier files folded so far — also the Compile-order index
    /// the file *currently being resolved* occupies (it folds after all earlier
    /// files), so the straddle fold stamps a same-file contribution with this
    /// index, the latest of all.
    pub(super) fn num_files(&self) -> usize {
        self.item_file_bases.len()
    }

    /// Resolve a fully-qualified export path to the handle a reference at `site`
    /// binds, if an earlier file exported one accessible from there. `path` is the
    /// `idText`-normalised segment list of a dotted reference (`["Shared", "foo"]`).
    ///
    /// The **latest accessible** binding in the path's export history wins: FCS
    /// resolves `M.x` to the newest `x`, but skips a `private` redeclaration
    /// inaccessible from `site` back to an earlier accessible one (fcs-dump: a public
    /// `let x` shadowed by a later `let private x` still binds the public value from
    /// outside — FS1094 only when *no* accessible binding remains). So this is
    /// [`Self::latest_accessible_value`] — the collapse model's recovery, which the
    /// complete per-path history makes possible.
    pub(super) fn lookup_qualified_path(
        &self,
        names: &NameTable,
        path: &[String],
        site: &[String],
    ) -> Option<ItemId> {
        self.latest_accessible_value(names, path, site)
    }

    /// The handle of the union/enum **case** at type-qualified `path` (`["Lib",
    /// "Color", "Red"]` = container + type + case), if an earlier file exported it
    /// **and** the declaring type is accessible from the reference site `site`. The
    /// cross-file counterpart of [`Resolver::type_case_path`](super::state::Resolver::type_case_path) — resolves a
    /// `Lib.Color.Red` / `open Lib; Color.Red` reference to the case.
    ///
    /// The accessibility gate carries the case's declaring-type access-root (`None`
    /// public; `Some(k)` = the `private` container prefix length): an inaccessible
    /// `type private` case is not imported by an `open` (FCS FS0039), so it must not
    /// resolve cross-file — a wrong target the ungated index produced.
    pub(super) fn type_qualified_case(
        &self,
        names: &NameTable,
        path: &[String],
        site: &[String],
    ) -> Option<ItemId> {
        self.type_qualified_cases
            .get(names, path)
            .filter(|(_, access_root_len)| accessible_from(*access_root_len, path, site))
            .map(|(id, _)| *id)
    }

    /// Whether an earlier file exports a type-qualified case at the path
    /// whose id is `id`, whatever the reference site: `false`, building
    /// nothing, when the table never interned the path.
    pub(super) fn holds_type_qualified_case(&self, names: &NameTable, id: Option<PathId>) -> bool {
        self.type_qualified_cases.get_id(names, id).is_some()
    }

    /// The lengths `k`, ascending, for which `names[..k]` followed by `written`
    /// is a path [`Self::type_qualified_case`] holds a case at, whatever the
    /// reference site: one walk along `names`, building no path.
    pub(super) fn type_qualified_case_prefix_lens(
        &self,
        names: &NameTable,
        question: &Extended,
    ) -> Vec<usize> {
        self.type_qualified_case_paths
            .suffix_member_prefix_lens(names, question)
    }

    /// Whether an earlier file exports a **type** at exactly `path`, and if so
    /// whether its case set is fully indexed (see [`Self::type_paths`]).
    pub(super) fn exported_type_at(&self, names: &NameTable, path: &[String]) -> Option<bool> {
        self.type_paths.get(names, path).map(|t| t.cases_enumerable)
    }

    /// The earlier-file type exported at the path whose id is `id` (`None`
    /// when the env's table never interned it): its [`TypeSlot`] — whether
    /// its name enters FCS's unqualified slot when an `open` brings it into
    /// scope (probes M20h–M20o) — and its [`ExportedTypePath::order`].
    pub(super) fn exported_type_by_id(
        &self,
        names: &NameTable,
        id: Option<PathId>,
    ) -> Option<ExportedTypePath> {
        self.type_paths.get_id(names, id).copied()
    }

    /// [`ExportedTypePath::order`]'s counterpart for the earlier-file union
    /// case `id` exported at exactly `path`: where the `open` of its container
    /// adds it among the container's types. `None` when `id` is no such case:
    /// a value, an exception, an active-pattern case, a signature-derived
    /// identity, or an export at another path.
    pub(super) fn union_case_order(
        &self,
        names: &NameTable,
        path: &[String],
        id: ItemId,
    ) -> Option<DeclOrder> {
        let record = self
            .value_exports
            .get(names, path)?
            .iter()
            .find(|r| r.id == id)?;
        Some((self.file_of(id), record.union_case_ordinal?))
    }

    /// The earlier-file types declared **directly** under `container` that an
    /// `open` written in `site` brings into FCS's unqualified slot, each with
    /// its declaring file: those whose [`SlotClass`] seen from `site`
    /// ([`TypeSlot::class_at`]) is not [`SlotClass::Keeps`] — a
    /// class/struct/enum (`Evicts`) or an abbreviation/delegate/undecidable-kind
    /// (`Unknown`), the same construction-capable set
    /// `type_name_is_value_slot_contestant`'s referenced-assembly mirror tests.
    /// `Keeps` types (unions, records, interfaces) never enter FCS's unqualified
    /// constructor slot, and an `open` brings no type inaccessible where it is
    /// written, so neither is a contestant. Feeds
    /// [`Resolver::project_namespace_contestant_names`](super::state::Resolver) —
    /// codex review of §7's machinery slice: a project namespace's own
    /// constructible type can evict a same-named value from a DIFFERENT
    /// surface (an assembly module sharing the open's FQN) exactly as an
    /// assembly namespace's constructible types already do
    /// ([`crate::assembly_env::AssemblyEnv::open_namespace_fold_surfaces`]),
    /// so it must join the fold's `contestant_names`, not be left uncounted.
    pub(super) fn direct_type_contestants(
        &self,
        names: &NameTable,
        container: &[String],
        site: &[String],
    ) -> Vec<(String, usize)> {
        self.type_paths
            .children(names, PathKey::of(names, container))
            .filter(|(_, t)| t.slot.class_in(container, site) != SlotClass::Keeps)
            .map(|(last, t)| (names.text(last).to_string(), t.file))
            .collect()
    }

    /// Whether a prefix of `names` is an exported project **value** path
    /// *accessible from `site`* — i.e. the reference is member access on a
    /// project value (`Demo.Calc.x` where `Demo.Calc` is a `let`). F# binds
    /// the value first (it shadows a same-named assembly type), so the
    /// assembly index must not be consulted; declining (Deferred) avoids a
    /// wrong assembly hit on a name collision.
    ///
    /// An **inaccessible** value never shadows: F# skips a `private` value
    /// the site cannot reach and falls through to the merged assembly —
    /// diagnostics-clean — both for a direct reading of the colliding name
    /// and for member access through it (FCS-probed 2026-07-18: impl-side
    /// `let private bar` / `let private Shared = {| bar = … |}` and the
    /// signature-side `val private bar`, each colliding with `RefLib`, all
    /// bind the assembly member cleanly).
    ///
    /// All prefixes are checked (`1..=names.len()`), though an *exact* value
    /// path is already caught by the cross-file `Item` branch before the
    /// assembly lookup runs — only proper-prefix value matches reach here.
    pub(super) fn is_project_value_prefixed(
        &self,
        names: &NameTable,
        path: &[String],
        site: &[String],
    ) -> bool {
        // A prefix is a project value only if it holds a *value* export — a
        // pattern-only active-pattern-case path (Stage 3a) is not a dottable value,
        // so it does not make `names` value-prefixed.
        (1..=path.len()).any(|k| {
            self.value_exports.get(names, &path[..k]).is_some_and(|h| {
                h.iter().any(|r| {
                    !r.pattern_only && accessible_from(r.access_root_len, &path[..k], site)
                })
            })
        })
    }

    /// The handle of the exported **ordinary value** (a `let`/static value, *not* a
    /// union/exception **case constructor**) at exactly `path`, if any. Used by the
    /// type-qualified-case lookup to detect a value that shadows the qualifier (F#
    /// reads `Color.Red` as member access on a value `Color`, but a *case*
    /// constructor `Color` — `type Color = Color | Red` — is not a dottable value and
    /// does not shadow). The source-latest export at the path (the last
    /// [`ExportRecord`]) counts: a later `let` shadowing an earlier case makes the
    /// path an ordinary value (correct — the value wins), while a path whose latest
    /// export is itself a case is *not* an ordinary value (returns `None`).
    pub(super) fn ordinary_value_at(&self, names: &NameTable, path: &[String]) -> Option<ItemId> {
        self.value_exports
            .get(names, path)
            // A pattern-only active-pattern case (Stage 3a) is not a value-namespace
            // export, so it must be transparent here — skip it and read the latest
            // ACTUAL value-space export (else a trailing AP case masks an underlying
            // ordinary value, making a `Container.Color.Red` qualifier resolve as a
            // case where FCS binds the value).
            .and_then(|h| h.iter().rev().find(|r| !r.pattern_only))
            .filter(|r| !r.is_case)
            .map(|r| r.id)
    }

    /// Whether some earlier file could put a module or namespace called `name`
    /// in scope anywhere: a nested module of the name
    /// ([`Self::project_module_simple_names`]), or a module header or
    /// namespace with `name` as any of its segments. Position-blind and
    /// over-approximate: FCS searches every module and namespace of a dotted
    /// expression head before any type of it, whichever tier brings it.
    pub(super) fn may_name_module_or_namespace(&self, names: &NameTable, name: &str) -> bool {
        self.project_module_simple_names.contains(name)
            || self
                .module_headers
                .iter()
                .any(|id| names.segments(id).contains(&name))
            || self
                .namespace_paths
                .iter()
                .any(|p| p.iter().any(|s| s == name))
    }

    /// Whether an earlier file declares a value- or constructor-space member
    /// at exactly `path` ([`ExportDecl::member_path`]), of any kind or
    /// accessibility.
    pub(super) fn declares_member_at(&self, names: &NameTable, path: &[String]) -> bool {
        self.member_decl_files.get(names, path).is_some()
            || self.value_exports.get(names, path).is_some()
    }

    /// Every earlier-file **ordinary value** (not a case, not an
    /// active-pattern case) exported at exactly `path`, in Compile order, with
    /// its accessibility root (see [`ExportRecord::access_root_len`]).
    pub(super) fn ordinary_values_at(
        &self,
        names: &NameTable,
        path: &[String],
    ) -> impl Iterator<Item = (ItemId, Option<usize>)> + '_ {
        self.value_exports
            .get(names, path)
            .into_iter()
            .flatten()
            .filter(|r| !r.is_case && !r.pattern_only)
            .map(|r| (r.id, r.access_root_len))
    }

    /// Whether `names` *is* exactly a declared project module path. Such a bare
    /// reference names the module itself (which we do not model as a def, and
    /// which shadows a same-named assembly type), so it defers. A path *under* a
    /// module — a proper-prefix match — is deliberately **not** caught here:
    /// the module and the assembly namespace merge, and F# falls through to the
    /// assembly when the module does not provide the tail (see
    /// [`Self::module_headers`]).
    pub(super) fn is_exact_project_module(&self, names: &NameTable, path: PathKey<'_>) -> bool {
        self.module_headers.contains(names, path)
    }

    /// [`Self::is_exact_project_module`] of `parent` extended by `name`, by
    /// id.
    pub(super) fn is_exact_project_module_child(
        &self,
        names: &NameTable,
        parent: PathKey<'_>,
        name: NameKey<'_>,
    ) -> bool {
        self.module_headers.contains_child(names, parent, name)
    }

    /// Whether `names` is rooted at (equal to, or a path under) a declared
    /// *nested* project module from an earlier file. Such a reference defers
    /// rather than falling through to a colliding assembly member — see
    /// [`Self::nested_module_paths`].
    pub(super) fn is_rooted_at_nested_module(
        &self,
        names: &NameTable,
        path: &PathPrefixes<'_>,
    ) -> bool {
        self.nested_module_paths.has_prefix_of(names, path)
    }

    /// [`Self::is_rooted_at_nested_module`] by the path's segments.
    pub(super) fn is_rooted_at_nested_module_path(
        &self,
        names: &NameTable,
        path: &[String],
    ) -> bool {
        self.nested_module_paths.has_prefix_of_path(names, path)
    }

    /// Whether `names` is rooted at (equal to, or a path under) a path an
    /// earlier file's augmentation head names — see
    /// [`Self::augmentation_head_paths`]. **Value namespace only.**
    pub(super) fn is_rooted_at_augmentation_head(
        &self,
        names: &NameTable,
        path: &PathPrefixes<'_>,
    ) -> bool {
        self.augmentation_head_paths.has_prefix_of(names, path)
    }

    /// Whether `names` is *exactly* a declared *nested* project module from an
    /// earlier file (not merely a path under one). The cross-file half of the
    /// enumerable-module predicate ([`Resolver::is_project_module_path`](super::state::Resolver::is_project_module_path)).
    pub(super) fn is_exact_nested_module(&self, names: &NameTable, path: PathKey<'_>) -> bool {
        self.nested_module_paths.contains(names, path)
    }

    /// Whether an earlier file binds **any resolvable entity along `path`** — a
    /// project value, module, type, or type-qualified case that FCS would resolve
    /// the reference into. The complete "does the project own this path" test the
    /// self-qualifier relaxation reads: a self reference through a module the
    /// project also supplies must NOT commit a referenced-assembly reading
    /// ([`Resolver::self_module_shadow_only`](super::state::Resolver::self_module_shadow_only)).
    ///
    /// The per-member merge (`docs`/[`Self::module_headers`]) fixes the prefix
    /// semantics: an **exact** match of any kind owns the path, and a value/type at
    /// a *proper* prefix is genuine member/static access on it — but a *module* at
    /// a proper prefix does **not** own the path (the module merges with the
    /// assembly namespace, so `List.rev` beside a project `N.List.fold2` still
    /// reaches FSharp.Core). Ungated by accessibility on purpose: this only ever
    /// *withholds* the relaxation (a conservative deferral, never a wrong commit),
    /// so an inaccessible earlier binding is safe to honour.
    pub(super) fn binds_along_path(&self, names: &NameTable, path: &[String]) -> bool {
        let prefix_ids = names.lookup_path_prefixes(path);
        let type_at = |k: usize| {
            self.type_paths
                .get_id(names, prefix_ids.get(k).copied())
                .is_some()
        };
        let value_at = |k: usize| {
            self.value_exports
                .get_id(names, prefix_ids.get(k).copied())
                .is_some_and(|h| h.iter().any(|r| !r.pattern_only))
        };
        let whole = PathKey::new(prefix_ids.get(path.len()).copied(), path);
        let exact = value_at(path.len())
            || self.module_headers.contains(names, whole)
            || self.nested_module_paths.contains(names, whole)
            // An augmentation head binds *members* along its path even though it
            // declares no type, and this predicate only ever withholds the
            // self-qualifier relaxation, so it counts here.
            || self.augmentation_head_paths.contains(names, whole)
            || type_at(path.len())
            || self.type_qualified_cases.get_id(names, whole.id).is_some();
        exact || (1..path.len()).any(|k| value_at(k) || type_at(k))
    }

    /// Whether an earlier file exports anything at exactly `path` in the
    /// value or pattern namespace, an active-pattern case included — the
    /// export history [`Self::binds_along_path`] reads with pattern-only
    /// cases filtered out.
    pub(super) fn exports_anything_at(&self, names: &NameTable, path: &[String]) -> bool {
        self.value_exports
            .get_id(names, names.lookup_path(path))
            .is_some()
    }

    /// Whether an earlier file defines a **real** nested `module X = …` at exactly
    /// `names` (see [`Self::real_nested_modules`] — unlike
    /// [`Self::is_exact_nested_module`]'s shadow set, a type/exception/alias/
    /// `extern` name does not answer).
    pub(super) fn is_real_nested_module(&self, names: &NameTable, path: PathKey<'_>) -> bool {
        self.real_nested_modules.contains(names, path)
    }

    /// [`Self::is_real_nested_module`] of `parent` extended by `name`, by id.
    pub(super) fn is_real_nested_module_child(
        &self,
        names: &NameTable,
        parent: PathKey<'_>,
        name: NameKey<'_>,
    ) -> bool {
        self.real_nested_modules.contains_child(names, parent, name)
    }

    /// The lengths `k` for which `names[..k]` followed by `suffix` is
    /// [an earlier file's module header](Self::is_exact_project_module) or
    /// [nested module](Self::is_exact_nested_module), reading each
    /// segment of `names` once per set.
    pub(super) fn module_suffix_prefix_lens(
        &self,
        names: &NameTable,
        question: &Extended,
    ) -> impl Iterator<Item = usize> {
        self.module_headers
            .suffix_member_prefix_lens(names, question)
            .into_iter()
            .chain(
                self.nested_module_paths
                    .suffix_member_prefix_lens(names, question),
            )
    }

    /// The lengths `k` for which `names[..k]` followed by `suffix` is
    /// [an earlier file's module header](Self::is_exact_project_module) or
    /// [real nested module](Self::is_real_nested_module), reading each
    /// segment of `names` once per set.
    pub(super) fn real_module_suffix_prefix_lens(
        &self,
        names: &NameTable,
        question: &Extended,
    ) -> impl Iterator<Item = usize> {
        self.module_headers
            .suffix_member_prefix_lens(names, question)
            .into_iter()
            .chain(
                self.real_nested_modules
                    .suffix_member_prefix_lens(names, question),
            )
    }

    /// The latest export at `path` the reference site `site` can **access**,
    /// selected from the path's export history by `keep` (which restricts to the
    /// value namespace — everything — or the constructor namespace — cases only).
    ///
    /// Walks the history newest-first and returns the first record that both
    /// satisfies `keep` and is *accessible* from `site`: a public export
    /// (`access_root_len` `None`) always is; a restricted one only when `site`
    /// lies within its access-root — the `k`-segment prefix of `path`, its
    /// declaring container or a `private` ancestor's container (F#'s inherited
    /// `private` rule, oracle-pinned; see [`ExportedItem::access_root_len`]).
    /// This is the one query the collapse model exposes; because the history is
    /// complete, a public export under a later inaccessible `private`
    /// redeclaration is still found.
    fn latest_accessible(
        &self,
        names: &NameTable,
        path: &[String],
        site: &[String],
        keep: impl Fn(&ExportRecord) -> bool,
    ) -> Option<ItemId> {
        let history = self.value_exports.get(names, path)?;
        history
            .iter()
            .rev()
            .find(|r| keep(r) && accessible_from(r.access_root_len, path, site))
            .map(|r| r.id)
    }

    /// The export at `path` an `open` of its container binds, among those
    /// accessible from `site` that satisfy `keep` (and, given `file`, were
    /// declared in that Compile-order file): the one FCS adds **last**. An
    /// `open` adds an earlier file's fragments file by file and, within a
    /// file, by [`fold_rank`] — the file's blocks are merged by then
    /// (`open_member_order`) — and by position within a rank, which is the
    /// history's own order.
    fn opened_member(
        &self,
        names: &NameTable,
        path: &[String],
        site: &[String],
        file: Option<usize>,
        keep: impl Fn(&ExportRecord) -> bool,
    ) -> Option<ItemId> {
        let history = self.value_exports.get(names, path)?;
        self.opened_member_in(history, path, site, file, keep)
    }

    /// [`Self::opened_member`], given `path`'s export history.
    fn opened_member_in(
        &self,
        history: &[ExportRecord],
        path: &[String],
        site: &[String],
        file: Option<usize>,
        keep: impl Fn(&ExportRecord) -> bool,
    ) -> Option<ItemId> {
        history
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                keep(r)
                    && file.is_none_or(|f| self.file_of(r.id) == f)
                    && accessible_from(r.access_root_len, path, site)
            })
            .max_by_key(|(at, r)| (self.file_of(r.id), r.rank, *at))
            .map(|(_, r)| r.id)
    }

    /// Whether **any** preceding project file exports a value named `name` in a
    /// container that is bare-visible here: the enclosing `namespace` (whose
    /// direct union/exception cases F# makes bare without an `open`) or the root.
    ///
    /// The project-side arm of the constructor fallback's "is this name a value?"
    /// question. `lookup` does not materialise a *namespace-direct* case from an
    /// earlier file into the value frame, and `decide_type_path` ignores values by
    /// design, so neither sees this. Deferral-only, so matching too eagerly is
    /// sound: the check is by simple name, ignoring accessibility and shadowing.
    pub(super) fn namespace_exports_value_named(
        &self,
        names: &NameTable,
        namespace: &[String],
        name: &str,
    ) -> bool {
        let mut container = namespace.to_vec();
        loop {
            if self.container_value_surface_could_supply(names, &container, name) {
                return true;
            }
            // An `[<AutoOpen>]` module *inside* this container puts its values in
            // bare scope too, and its export is keyed under the module path
            // (`Demo.A.Thing`), which the container probe above never reaches.
            // Recurses, since an auto-open module may hold another.
            let mut frontier = self.auto_open_modules_directly_in(&container);
            while let Some(module) = frontier.pop() {
                if self.container_value_surface_could_supply(names, &module, name) {
                    return true;
                }
                frontier.extend(self.auto_open_modules_directly_in(&module));
            }
            if container.pop().is_none() {
                return false;
            }
        }
    }

    /// Whether `container` could contribute a bare value named `name` from a
    /// preceding file: an enumerated export of that name, **or** the container's
    /// *residue*.
    ///
    /// [`Self::modules_with_hidden_values`] is the project-side twin of
    /// [`OpenFoldSurface::residue`](crate::OpenFoldSurface::residue): a container
    /// declaring union cases, exception constructors, active patterns or aliases
    /// has value-space names the export index cannot enumerate, so an absent
    /// `value_exports` row there is not evidence of absence. Consulting it is what
    /// keeps this from being a bespoke query that re-derives the fold badly.
    fn container_value_surface_could_supply(
        &self,
        names: &NameTable,
        container: &[String],
        name: &str,
    ) -> bool {
        if self.modules_with_hidden_values.contains(container) {
            return true;
        }
        let mut path = container.to_vec();
        path.push(name.to_string());
        self.value_exports
            .get(names, &path[..])
            .is_some_and(|history| !history.is_empty())
    }

    /// The `(name, id)` of every **value** exported directly under `module_path`
    /// in Compile-order `file`, accessible from `site` — the members a single
    /// `[<AutoOpen>]` fragment at `file` contributes to the fold (Stage 5). Like
    /// [`Self::direct_value_children`] but pinned to one file, so a plain
    /// augmentation elsewhere neither adds a spurious member nor hides this
    /// fragment's own.
    pub(super) fn fragment_value_children(
        &self,
        names: &NameTable,
        module_path: &[String],
        file: usize,
        site: &[String],
    ) -> Vec<(String, ItemId)> {
        self.opened_children(names, module_path, site, Some(file), |r| !r.pattern_only)
    }

    /// The `(name, id)` of every **constructor case** exported directly under
    /// `module_path` in Compile-order `file`, accessible from `site` — the
    /// constructor-namespace twin of [`Self::fragment_value_children`].
    pub(super) fn fragment_constructor_children(
        &self,
        names: &NameTable,
        module_path: &[String],
        file: usize,
        site: &[String],
    ) -> Vec<(String, ItemId)> {
        self.opened_children(names, module_path, site, Some(file), |r| r.is_case)
    }

    /// The latest export at `path` accessible from `site`, counting **values and
    /// cases** (a case is a value in expression position). The value-namespace
    /// query — feeds [`Self::direct_value_children`] and, once built, the
    /// straddle's value slot.
    pub(super) fn latest_accessible_value(
        &self,
        names: &NameTable,
        path: &[String],
        site: &[String],
    ) -> Option<ItemId> {
        // A value or a value-live union/exception case — never a pattern-only
        // active-pattern case (FS0039 in expression position; Stage 3a).
        self.latest_accessible(names, path, site, |r| !r.pattern_only)
    }

    /// The `(name, id)` of every export directly under `module_path` that an
    /// `open` of it binds ([`Self::opened_member`]) among those `keep`
    /// accepts, accessible from `site` and, given `file`, declared in that
    /// Compile-order file. Read from the export map's parent index, not a
    /// scan of every export.
    fn opened_children(
        &self,
        names: &NameTable,
        module_path: &[String],
        site: &[String],
        file: Option<usize>,
        keep: impl Fn(&ExportRecord) -> bool,
    ) -> Vec<(String, ItemId)> {
        let mut path = module_path.to_vec();
        path.push(String::new());
        self.value_exports
            .children(names, PathKey::of(names, module_path))
            .filter_map(|(name, _)| {
                let name = names.text(name);
                *path.last_mut().expect("the child's slot") = name.to_string();
                self.opened_member(names, &path, site, file, &keep)
                    .map(|id| (name.to_string(), id))
            })
            .collect()
    }

    /// The `(name, id)` of every earlier-file **value** exported *directly* under
    /// `module_path` that is accessible from `site` — its qualified path is exactly
    /// `[module_path…, name]`, one segment beyond it. The values an `open
    /// <module_path>` brings into unqualified scope from preceding Compile-order
    /// files (substep 3); a value nested deeper (in a submodule) has a longer path
    /// and is excluded. Each name resolves to the export the `open` binds
    /// ([`Self::opened_member`]), so a name whose only exports are inaccessible
    /// `private` ones is omitted (it stays invisible to the `open`), and a public
    /// export shadowed by a later inaccessible `private` is recovered.
    ///
    /// [`Self::direct_children`] is what the walk calls; this is its
    /// reference, which a debug build checks it against.
    #[cfg(any(test, debug_assertions))]
    pub(super) fn direct_value_children(
        &self,
        names: &NameTable,
        module_path: &[String],
        site: &[String],
    ) -> Vec<(String, ItemId)> {
        self.opened_children(names, module_path, site, None, |r| !r.pattern_only)
    }

    /// What an `open` of `module_path` from `site` binds of the earlier
    /// files' exports directly under it: [`Self::direct_value_children`],
    /// [`Self::direct_constructor_children`], and the names among them for
    /// which [`Self::module_value_may_be_constant_pattern`] holds.
    ///
    /// One pass over the path's children, each export history read from the
    /// parent index where it was found: the three answers ask the same
    /// histories, and the per-name forms look each one up again by its full
    /// path. A debug build checks the pass against them.
    pub(super) fn direct_children(
        &self,
        names: &NameTable,
        module_path: &[String],
        site: &[String],
    ) -> DirectChildren {
        let mut path = module_path.to_vec();
        path.push(String::new());
        let mut out = DirectChildren::default();
        for (name, history) in self
            .value_exports
            .children(names, PathKey::of(names, module_path))
        {
            let name = names.text(name);
            let slot = path.last_mut().expect("the child's slot");
            slot.clear();
            slot.push_str(name);
            if let Some(id) = self.opened_member_in(history, &path, site, None, |r| !r.pattern_only)
            {
                out.values.push((name.to_string(), id));
            }
            if let Some(id) = self.opened_member_in(history, &path, site, None, |r| r.is_case) {
                out.ctors.push((name.to_string(), id));
            }
            if self.history_may_be_constant_pattern(history, &path, site) {
                out.constant_patterns.insert(name.to_string());
            }
        }
        #[cfg(debug_assertions)]
        {
            assert_eq!(
                out.values,
                self.direct_value_children(names, module_path, site),
                "direct values under {module_path:?} from {site:?}"
            );
            assert_eq!(
                out.ctors,
                self.direct_constructor_children(names, module_path, site),
                "direct constructors under {module_path:?} from {site:?}"
            );
            for (name, _) in out.values.iter().chain(&out.ctors) {
                let mut path = module_path.to_vec();
                path.push(name.clone());
                assert_eq!(
                    out.constant_patterns.contains(name),
                    self.module_value_may_be_constant_pattern(names, &path, site),
                    "constant pattern at {path:?} from {site:?}"
                );
            }
        }
        out
    }

    /// Whether an assembly reading of the qualified path `names` is withheld
    /// by a **signature screen** (see [`Self::sig_screens`]): some signatured
    /// module root is a proper prefix of `names` and a segment past the root
    /// appears in that signature's name set — so the signature *may* expose
    /// the path, FCS would bind the `.fsi`, and Stage 1 (which commits no
    /// signature identity) must defer rather than commit the merged assembly
    /// member. A residual whose every segment is absent from the signature
    /// text provably cannot be signature-exposed and falls through.
    /// Whether any signature screen is in force — the cheap pre-check that
    /// lets the per-candidate screen walks short-circuit in the (typical)
    /// signature-free project.
    pub(super) fn has_sig_screens(&self) -> bool {
        !self.sig_screens.is_empty()
    }

    /// Record a headerless implementation file's **implicit filename
    /// module** as a defer-only assembly shadow. Sema's export model keeps
    /// anonymous-root values un-addressable, yet FCS exposes them under the
    /// implicit module — so a colliding assembly path rooted there must
    /// defer, never commit the assembly member FCS would shadow with the
    /// project value (surfaced by the signature matrix's headerless axis;
    /// a *paired* headerless impl is covered per-name by its signature's
    /// screen instead, which keeps the hidden-member assembly fall-through).
    /// Joins `nested_module_paths` (the qualified-path shadow) and its own
    /// set (the `open`-fold demotion — kept apart so real nested modules,
    /// whose members *are* modelled, keep their definite open entries).
    pub(super) fn note_implicit_module_shadow(&mut self, names: &NameTable, path: Vec<String>) {
        self.nested_module_paths.insert(names, &path);
        self.implicit_module_shadows.insert(path);
    }

    /// Whether an `open` of `opened` reaches into an implicit-module shadow
    /// (at or under it): the merged project half's values cannot be
    /// enumerated, so every assembly entry the open folds must defer.
    pub(super) fn implicit_module_open_screened(&self, opened: &[String]) -> bool {
        self.implicit_module_shadows
            .iter()
            .any(|p| opened.starts_with(p.as_slice()))
    }

    /// Whether `mp` **or anything under it** carries a borrowed-name hidden
    /// marker (see [`Self::opaque_hidden_value_modules`]): an `open` of `mp`
    /// may then bring value-space names no signature soup demotes per-name.
    ///
    /// The subtree, not the exact path, is the right question: an `open`
    /// publishes the module's own names *and* those of its `[<AutoOpen>]`
    /// descendants, so a borrowed marker anywhere below `mp` reaches the same
    /// reading site (fsc-probed: an auto-open nested module holding an
    /// auto-open abbreviation publishes the abbreviated type's statics at the
    /// outer `open`). Every name an `open` can publish comes from this
    /// subtree, which is what closes the rescue's soundness argument.
    pub(super) fn opaque_hidden_value_module(&self, mp: &[String]) -> bool {
        self.opaque_hidden_value_modules
            .iter()
            .any(|path| path.starts_with(mp))
    }

    /// Whether every attribute `screen`'s signature writes is the attribute
    /// it spells as far as `[<AutoOpen>]` and `[<RequireQualifiedAccess>]` go:
    /// the [`super::contributors::core_attribute_spellings_trusted`] rule over
    /// all of the signature's spellings at once, with every file folded so
    /// far ([`Self::core_attribute_alias_declared`]) and the fold's assembly
    /// env ([`Self::assembly_core_attribute_aliases`]). It is the conjunction
    /// of the rule over each of the signature's attribute lists, which is how
    /// a file's own walk asks it.
    pub(super) fn trusts_attribute_spellings_of(&self, screen: &SigScreen) -> bool {
        super::contributors::core_attribute_spellings_trusted(
            self.core_attribute_alias_declared,
            &self.assembly_core_attribute_aliases,
            screen.attribute_spellings.iter().map(String::as_str),
        )
    }

    pub(super) fn sig_screened_path(&self, names: &[String]) -> bool {
        self.screened_path(names, false)
    }

    /// The **case-lookup** flavour of [`Self::sig_screened_path`]: also
    /// exempt on an exactly-exported *type-qualified case* path. Only the
    /// type-qualified case commit sites may use this — a value-namespace
    /// lookup on such a path must stay vetoed (FCS binds the signature's
    /// case ahead of a same-path earlier-fragment value; see
    /// [`SigScreen::exported_case_paths`]).
    pub(super) fn sig_screened_case_path(&self, names: &[String]) -> bool {
        self.screened_path(names, true)
    }

    fn screened_path(&self, names: &[String], case_exempt: bool) -> bool {
        // A reading landing exactly on a signature's exactly-modelled
        // exported surface is exempt (Stage 2): the export itself is the
        // commit FCS makes, and before the impl's slot the fall-through to
        // the merged assembly / earlier project candidate is FCS's verdict
        // too (probed). The exemption spans screens **forward only**: an
        // EARLIER screen's veto is overridden by a later-or-same fragment's
        // exact export (the later fragment's surface wins the merge, FCS-
        // probed: a later `val x` beats an earlier sig's unmodelled mention
        // of `x`), but a LATER screen's veto stands — its fragment could
        // expose an unmodelled `x` that shadows the earlier export, so a
        // commit would be a guess.
        let exempt = |s: &SigScreen| {
            s.exported_value_paths.contains(names)
                || (case_exempt && s.exported_case_paths.contains(names))
        };
        // Only a **materialised** export (its implementation slot already
        // folded — `item_file_bases.len()` is the number of folded files,
        // i.e. the reading file's Compile index) may override ANOTHER
        // screen's veto: an unmaterialised signature's surface does not
        // exist yet for this reader, and FCS still binds the latest
        // materialised fragment (probe: `[First.fs, A.fsi, A.fs, B.fsi,
        // Between.fs, B.fs]` — Between's `N.M.x` binds A.fsi, so B's
        // pending export must not cancel A's screen). A screen's OWN exact
        // export cancels its own veto unconditionally — pre-materialisation
        // the fall-through to lower candidates is the probed verdict.
        let now = self.item_file_bases.len();
        let latest_published_exempt = self
            .sig_screens
            .iter()
            .filter(|(s, rank)| *rank < now && exempt(s))
            .map(|(_, rank)| *rank)
            .max();
        self.sig_screens.iter().any(|(screen, rank)| {
            if exempt(screen) {
                return false;
            }
            if latest_published_exempt.is_some_and(|j| j >= *rank) {
                return false;
            }
            screen.roots.iter().any(|root| {
                names.len() > root.path.len()
                    && names.starts_with(&root.path)
                    && names[root.path.len()..]
                        .iter()
                        .any(|seg| screen.names.contains(seg))
            })
            // A namespace-direct case/exception the signature exposes owns
            // its path outright: any reading at or under it defers (FCS
            // binds the case and member-errors on a residual).
            || screen
                .value_paths
                .iter()
                .any(|vp| names.starts_with(vp))
        })
    }

    /// The open-fold counterpart of [`Self::sig_screened_path`]: whether the
    /// bare name `name`, folded into scope by opening the assembly surface at
    /// `opened`, is screened. Two reaches:
    /// - `opened` at or under a signatured root: the entry's qualified path is
    ///   `opened + [name]`, so the ordinary path screen applies;
    /// - a signatured root strictly *under* `opened` (the surface of an
    ///   `open <namespace>` can fold an `[<AutoOpen>]` submodule's members,
    ///   whose provenance the entry no longer carries): screen on the name
    ///   alone — coarser, deferral-only.
    ///
    /// An open asks it of every name through
    /// [`Self::open_name_screen`](super::open_name_screen), which takes what
    /// depends on `opened` alone once; this per-name form is that screen's
    /// reference, which a debug build checks it against on every name.
    #[cfg(any(test, debug_assertions))]
    pub(super) fn sig_screened_open_name(&self, opened: &[String], name: &str) -> bool {
        // The exactly-modelled exemption (Stage 2), as for
        // [`Self::sig_screened_path`] (value-namespace half only — a
        // type-qualified case is never a bare open-fold entry), with the
        // same forward-only cross-screen scope: the folded entry's
        // qualified path is `opened + [name]` — when a later-or-same
        // fragment's signature exports precisely that path, the entry the
        // project half pushes IS the commit FCS makes (and pre-impl the
        // assembly entry is FCS's verdict).
        let mut full = opened.to_vec();
        full.push(name.to_string());
        // Same materialisation gate as [`Self::screened_path`]: only a
        // published export overrides another screen's veto; a screen's own
        // export always answers its own concern.
        let now = self.item_file_bases.len();
        let latest_published_exempt = self
            .sig_screens
            .iter()
            .filter(|(s, rank)| *rank < now && s.exported_value_paths.contains(&full))
            .map(|(_, rank)| *rank)
            .max();
        self.sig_screens.iter().any(|(screen, rank)| {
            if screen.exported_value_paths.contains(&full) {
                return false;
            }
            if latest_published_exempt.is_some_and(|j| j >= *rank) {
                return false;
            }
            screen.roots.iter().any(|root| {
                if opened.starts_with(&root.path) {
                    opened[root.path.len()..]
                        .iter()
                        .any(|seg| screen.names.contains(seg))
                        || screen.names.contains(name)
                } else {
                    root.path.len() > opened.len()
                        && root.path.starts_with(opened)
                        && screen.names.contains(name)
                }
            })
            // A namespace-direct case/exception: the folded entry's
            // qualified path is `opened + [name]` — screened when it sits at
            // or under an exposed value path (and when the opened surface
            // itself is under one, every entry of it is).
            || screen.value_paths.iter().any(|vp| {
                opened.starts_with(vp)
                    || (vp.len() == opened.len() + 1
                        && vp.starts_with(opened)
                        && vp.last().is_some_and(|last| last == name))
            })
        })
    }

    /// Fold one resolved file's exports into the accumulator: index its
    /// module-qualified value paths (for cross-file lookup *and* the project
    /// value-shadow check) and record its declared module headers (from the
    /// header, so a value-less module counts). The namespace segments above a
    /// module are *not* recorded; they merge with assemblies. Also advances the
    /// item count. Called by [`resolve_project`](super::resolve_project) after each file.
    ///
    /// **Lockstep invariant:** the incremental fold decides whether a
    /// recomputed file leaves the accumulator unchanged (so the fold may reuse
    /// the suffix) by comparing the file's [`FoldContribution`], and a part of
    /// `file` read here and not compared there would let it reuse a stale
    /// suffix. This reads `file` in two ways only:
    ///
    /// - its [`DirectContribution`], the part of that value folded as it is,
    ///   which [`Self::fold_direct`] destructures with no [`FileSurface`] in
    ///   scope, so what it folds is what is compared by construction;
    /// - the export indices derived from it. The value holds the unscreened
    ///   derivation, which is what this folds for a file no signature screens;
    ///   for a paired implementation this folds the screened one instead, and
    ///   the `incremental ≡ batch` differential (`resolve_incremental_diff.rs`)
    ///   is the only machine check that comparing the former suffices.
    ///
    /// Every index is derived from the file's source-ordered
    /// [`ExportDecl`] list
    /// ([`FileExportIndices::from_decls`]); the derivation reproduces the legacy
    /// per-feature export fields exactly (`docs/export-decl-model-plan.md` Stage 2).
    ///
    /// `paired_screen` is the screen of the signature this file is the paired
    /// implementation of, if any (`docs/fsi-signature-restriction-plan.md`
    /// Stage 1): the derivation then **drops the file's value/case identity
    /// exports** — the signature restricts them, and Stage 1 emits no
    /// signature identity to replace them — while keeping every defer-only
    /// shadow and marker ([`FileExportIndices::from_decls_screened`]).
    /// `partner` is the file's pairing-partner Compile index, if any: a
    /// signature publishes its screen only when a following implementation
    /// consumes it (an unpaired signature constrains nothing — FCS-probed),
    /// and that implementation's index is the screen's materialisation rank
    /// (see [`Self::sig_screens`]).
    pub(super) fn extend_with(
        &mut self,
        file: &FileSurface,
        names: &NameTable,
        paired_screen: Option<&SigScreen>,
        partner: Option<usize>,
    ) {
        // Record this file's id base BEFORE interning its items, so [`Self::file_of`]
        // maps any exported id back to its Compile-order file (the straddle fold's
        // per-name provenance).
        self.item_file_bases.push(self.count);
        // This file's Compile-order index — the fragment provenance the auto-open
        // fold reads (the base was just pushed, so `len - 1` is this file).
        let file_idx = self.item_file_bases.len() - 1;

        self.fold_direct(file.direct_contribution(), file_idx, paired_screen, partner);

        // `fold_direct` has recorded whether this file declares a core
        // attribute alias, so the trust below is this file's included.
        let trust_attribute_spellings =
            paired_screen.is_some_and(|screen| self.trusts_attribute_spellings_of(screen));
        if let Some(screen) = paired_screen {
            self.signatured_namespaces
                .extend(screen.namespaces.iter().cloned());
            for (namespace, name) in &screen.namespace_slot_type_names {
                self.signatured_slot_type_names
                    .entry(namespace.clone())
                    .or_default()
                    .insert(name.clone());
            }
        }
        let idx = match paired_screen {
            None => FileExportIndices::from_decls(file, names),
            Some(screen) => FileExportIndices::from_decls_screened(
                file,
                names,
                screen,
                trust_attribute_spellings,
            ),
        };
        for (set, paths) in [
            (&mut self.module_headers, &idx.module_headers),
            (&mut self.nested_module_paths, &idx.nested_module_paths),
            (
                &mut self.augmentation_head_paths,
                &idx.augmentation_head_paths,
            ),
            (&mut self.real_nested_modules, &idx.real_nested_modules),
        ] {
            for path in paths {
                set.insert_id(names, path.id());
            }
        }
        for (path, entry) in idx.type_qualified_cases {
            let is_new = self
                .type_qualified_cases
                .get_id(names, Some(path.id()))
                .is_none();
            self.type_qualified_cases.insert_id(names, path.id(), entry);
            if is_new {
                self.type_qualified_case_paths.insert_id(names, path.id());
            }
        }
        for (path, (cases_enumerable, slot, ordinal)) in idx.type_paths {
            self.type_paths.insert_id(
                names,
                path.id(),
                ExportedTypePath {
                    cases_enumerable,
                    slot,
                    file: file_idx,
                    ordinal,
                },
            );
        }
        for ns in idx.namespace_paths {
            self.namespace_paths.insert(ns.spell(names));
        }
        for hidden in idx.modules_with_hidden_values {
            self.modules_with_hidden_values.insert(hidden.spell(names));
        }
        for hidden in idx.opaque_hidden_value_modules {
            self.opaque_hidden_value_modules.insert(hidden.spell(names));
        }
        for (namespace, name) in idx.namespace_shadow_names {
            self.namespace_shadow_names
                .entry(namespace)
                .or_default()
                .insert(name);
        }
        for (path, superseded) in idx.opaque_cases {
            // Superseded only where every declaration of the path is.
            *self.opaque_cases.entry(path.spell(names)).or_insert(true) &= superseded;
        }
        for auto_open in idx.auto_open_module_paths {
            self.auto_open_module_paths
                .push((auto_open.spell(names), file_idx));
        }
        for path in idx.member_decls {
            self.member_decl_files
                .update_id(names, path.id(), |files| files.push(file_idx));
        }
        for (path, record) in idx.value_exports {
            // Append to the path's export history in Compile order — every export
            // is kept, so a query can pick the latest *accessible* one (the value /
            // constructor namespaces read this same history through different
            // predicates; no export is lost to a shadow).
            self.item_paths.insert(record.id, path.id());
            self.value_exports
                .update_id(names, path.id(), |history| history.push(record));
        }
        for id in idx.case_item_ids {
            self.case_item_ids.insert(id);
        }
        self.plain_union_case_ids.extend(idx.plain_union_case_ids);
        self.attributed_case_ids.extend(idx.attributed_case_ids);
        self.attributed_module_item_ids
            .extend(idx.attributed_module_item_ids);
        self.rejecting_case_names.extend(idx.rejecting_case_names);
        for id in idx.attributed_value_ids {
            self.attributed_value_ids.insert(id);
        }
        for (id, root) in idx.case_repr_roots {
            self.case_repr_roots.insert(id, root);
        }
        for (id, shape) in idx.active_pattern_shapes {
            self.active_pattern_shapes.insert(id, shape);
        }
    }

    /// Fold the part of a file's [`FoldContribution`] that
    /// [`Self::extend_with`] folds as it is ([`DirectContribution`]), for the
    /// file at Compile-order index `file_idx`; `paired_screen` and `partner`
    /// are `extend_with`'s.
    ///
    /// It reads the contribution only by destructuring it, so a field that
    /// is compared and not folded here is an unused binding.
    fn fold_direct(
        &mut self,
        direct: DirectContribution<'_>,
        file_idx: usize,
        paired_screen: Option<&SigScreen>,
        partner: Option<usize>,
    ) {
        let DirectContribution {
            item_count,
            placed_decls,
            unplaced_types,
            unplaced_type_places,
            own_module_simple_names,
            contributions,
            declares_core_attribute_alias,
            sig_screen,
        } = direct;

        // A paired signature file's own contribution is its screen alone
        // (Stage 1: it exports nothing; its decl list is empty, so the
        // derivation in `extend_with` folds nothing else from it).
        if let Some(impl_idx) = partner
            && let Some(screen) = sig_screen
        {
            self.sig_screens.push((Arc::clone(screen), impl_idx));
        }

        // Written attribute names are trustworthy only while nothing so far
        // (this file included) can rename or impersonate the two whose
        // presence the signature derivation reads.
        self.core_attribute_alias_declared |= declares_core_attribute_alias;

        // The attribute resolution's cross-file project-type guard
        // ([`Resolver::project_type_named`](super::state::Resolver)): a bare
        // attribute name a preceding file's type could satisfy must defer,
        // because bare cross-file project types are not otherwise indexed for
        // the tiered walk. Fed from every type the file declares, placed or
        // not, rather than its qualified exports — a headerless (anonymous
        // module) file exports no type paths, yet F# still exposes its types
        // to later files through the implicit filename module (codex on this
        // stage). A signature adds nothing here: its types reach later files
        // as unplaced entries, and its implementation's own names follow.
        if sig_screen.is_none() {
            self.project_type_simple_names
                .extend(own_type_simple_names(placed_decls.0, unplaced_types));
        }
        // A signature screens its implementation: what a later file sees is
        // the signature's declaration, which may differ, so the
        // implementation's placements are withheld.
        for (index, decl) in placed_decls.iter() {
            let t = match decl {
                LaterFileDecl::Type(t) => t,
                LaterFileDecl::Module(path) => {
                    // A screened implementation's modules are the
                    // signature's to place.
                    let entry = paired_screen.is_none().then_some((file_idx, index));
                    self.earlier_modules
                        .entry(path.to_vec())
                        .or_default()
                        .push(entry);
                    continue;
                }
            };
            let name = t.path.last().expect("a placed type has a name");
            let entry = paired_screen.is_none().then(|| EarlierType {
                file: file_idx,
                index,
                path: t.path.to_vec(),
                arity: t.arity,
                access_root: t.access_root,
            });
            self.earlier_types
                .entry(name.clone())
                .or_default()
                .push(entry);
            self.earlier_type_arities
                .entry(name.clone())
                .or_default()
                .push(EarlierArity {
                    path: Some(t.path.to_vec()),
                    arity: Some(t.arity),
                    screened: paired_screen.is_some(),
                });
        }
        for (name, &unplaced) in unplaced_types {
            self.earlier_types
                .entry(name.clone())
                .or_default()
                .extend(std::iter::repeat_n(None, unplaced));
            let known = unplaced_type_places
                .get(name)
                .map_or(&[][..], Vec::as_slice);
            let arities = self.earlier_type_arities.entry(name.clone()).or_default();
            arities.extend(known.iter().map(|(path, a)| EarlierArity {
                path: Some(path.clone()),
                arity: Some(*a),
                screened: paired_screen.is_some(),
            }));
            arities.extend(std::iter::repeat_n(
                EarlierArity {
                    path: None,
                    arity: None,
                    screened: paired_screen.is_some(),
                },
                unplaced.saturating_sub(known.len()),
            ));
        }
        // The dotted half of the same shadow, fed from the same file in the
        // same call: the veto's soundness is that a name the project declares
        // nowhere cannot be hiding inside an auto-open module, and that holds
        // only while every file contributes both indices together.
        self.project_module_simple_names
            .extend(own_module_simple_names.iter().cloned());
        // What the file contributes through routes the walk does not model.
        self.root_contribution.merge(&contributions.root);
        self.custom_operations
            .merge(&contributions.custom_operations);
        self.custom_operation_alias_declared |= contributions.declares_custom_operation_alias;
        self.extension_statics
            .extend(contributions.extension_statics.iter().cloned());
        self.slot_attribute_alias_declared |= contributions.declares_slot_attribute_alias;
        for (path, c) in &contributions.module_opens {
            self.module_open_contributions
                .entry(path.clone())
                .or_default()
                .merge(c);
        }
        for (path, c) in &contributions.namespace_opens {
            self.namespace_open_contributions
                .entry(path.clone())
                .or_default()
                .merge(c);
        }
        self.count += u32::try_from(item_count).expect("more than u32::MAX items in one file");
    }

    /// The container outside which the earlier-file case `id` is unusable,
    /// when its union's representation is `private` (see
    /// [`Self::case_repr_roots`]).
    pub(super) fn case_repr_root(&self, id: ItemId) -> Option<&[String]> {
        self.case_repr_roots.get(&id).map(Vec::as_slice)
    }

    /// Whether `id` is an earlier file's exported **constructor case** (see
    /// [`Self::case_item_ids`]).
    pub(super) fn is_case_item(&self, id: ItemId) -> bool {
        self.case_item_ids.contains(&id)
    }

    /// Whether `id` is an earlier file's unattributed **union** case (see
    /// [`Self::plain_union_case_ids`]).
    pub(super) fn is_plain_union_case_item(&self, id: ItemId) -> bool {
        self.plain_union_case_ids.contains(&id)
    }

    /// Where an earlier file's case `id` may carry an error-level attribute
    /// (see [`Self::attributed_case_ids`]); nowhere for any other item.
    pub(super) fn earlier_case_attributes(&self, id: ItemId) -> CaseAttributes {
        self.attributed_case_ids
            .get(&id)
            .copied()
            .unwrap_or_default()
    }

    /// Whether an earlier file's union case or exception named `name` may be
    /// one whose use FCS rejects (see [`Self::rejecting_case_names`]).
    pub(super) fn may_name_rejecting_case(&self, name: &str) -> bool {
        self.rejecting_case_names.contains(name)
    }

    /// Whether `id` is an earlier file's export under a module that may carry
    /// an error-level attribute (see [`Self::attributed_module_item_ids`]).
    pub(super) fn is_attributed_module_item(&self, id: ItemId) -> bool {
        self.attributed_module_item_ids.contains(&id)
    }

    /// Whether `id` is an earlier file's **attributed** module-level value
    /// (see [`Self::attributed_value_ids`]) — a maybe-literal, which contests
    /// the pattern namespace as a constant pattern.
    pub(super) fn is_attributed_item(&self, id: ItemId) -> bool {
        self.attributed_value_ids.contains(&id)
    }

    /// Whether `path` (a module child, container + name) exports an
    /// **attributed value accessible from `site`** — a maybe-literal constant
    /// pattern. FCS folds an opened module's vals *after* its tycons
    /// (`AddModuleOrNamespaceContentsToNameEnv`: exceptions → tycons → vals),
    /// so such a value beats the module's own same-named case in bare pattern
    /// position **regardless of their source order** — the case must defer
    /// ([`OpenScope::pattern_suppressed_case_ids`](crate::resolve::open_scope::OpenScope::pattern_suppressed_case_ids)(super::state::Resolver)).
    /// An inaccessible value is filtered exactly as FCS filters it from the
    /// opened environment, leaving the case committed.
    pub(super) fn module_value_may_be_constant_pattern(
        &self,
        names: &NameTable,
        path: &[String],
        site: &[String],
    ) -> bool {
        self.value_exports
            .get(names, path)
            .is_some_and(|history| self.history_may_be_constant_pattern(history, path, site))
    }

    /// [`Self::module_value_may_be_constant_pattern`], given `path`'s export
    /// history.
    fn history_may_be_constant_pattern(
        &self,
        history: &[ExportRecord],
        path: &[String],
        site: &[String],
    ) -> bool {
        history.iter().any(|rec| {
            self.attributed_value_ids.contains(&rec.id)
                && accessible_from(rec.access_root_len, path, site)
        })
    }

    /// The `(name, id)` of every earlier-file **constructor case** exported
    /// directly under `module_path` that is accessible from `site` — the
    /// constructor pass of [`Resolver::open_module_values`](super::state::Resolver::open_module_values).
    /// Mirrors [`Self::direct_value_children`], but each name resolves to the
    /// case an `open` binds ([`Self::opened_member`]), so a case shadowed at
    /// its path by an ordinary `let` value is still enumerated (the constructor
    /// namespace, live in pattern position).
    ///
    /// [`Self::direct_children`] is what the walk calls; this is its
    /// reference, which a debug build checks it against.
    #[cfg(any(test, debug_assertions))]
    pub(super) fn direct_constructor_children(
        &self,
        names: &NameTable,
        module_path: &[String],
        site: &[String],
    ) -> Vec<(String, ItemId)> {
        self.opened_children(names, module_path, site, None, |r| r.is_case)
    }

    /// The recognizer [`ActivePatternShape`] of the earlier-file **active-pattern
    /// case** with handle `id`, if any (Stage 3a). A use whose applied head resolved
    /// to a cross-file AP case (`Resolution::Item`) looks the shape up here to split
    /// its arguments; a non-AP `Item` (an ordinary value, a union/exception case) is
    /// absent. See [`Self::active_pattern_shapes`].
    pub(super) fn active_pattern_shape_of(&self, id: ItemId) -> Option<ActivePatternShape> {
        self.active_pattern_shapes.get(&id).copied()
    }

    /// Whether `path` is a declared earlier-file project **namespace** (see
    /// [`Self::namespace_paths`]).
    pub(super) fn is_namespace(&self, path: &[String]) -> bool {
        self.namespace_paths.contains(path)
    }

    /// Whether an earlier file exports a direct `[<AutoOpen>]` module under
    /// `namespace`.
    pub(super) fn has_auto_open_module_in_namespace(&self, namespace: &[String]) -> bool {
        !self.auto_open_modules_directly_in(namespace).is_empty()
    }

    /// The qualified paths of earlier-file **non-`private`** `[<AutoOpen>]`
    /// modules directly under `container` (see [`is_directly_in`]) — the
    /// cross-file half of [`Resolver::project_auto_open_submodules_in`](super::Resolver::project_auto_open_submodules_in)
    /// (`resolve/lookup.rs`), which also collects the same-file half and
    /// recurses to fold a project namespace's auto-open descendants like the
    /// assembly namespace half's `[<AutoOpen>]` recursion
    /// (`AssemblyEnv::open_namespace_fold_surfaces`).
    pub(super) fn auto_open_modules_directly_in(&self, container: &[String]) -> Vec<Vec<String>> {
        self.auto_open_module_paths
            .iter()
            .filter(|(p, _)| is_directly_in(p, container))
            .map(|(p, _)| p.clone())
            .collect()
    }

    /// The earlier-file non-`private` `[<AutoOpen>]` **fragments** directly in
    /// `container`, as `(path, file)` pairs (Stage 5). Unlike
    /// [`Self::auto_open_modules_directly_in`] (paths only), it keeps the
    /// declaring file — a module may appear more than once, once per fragment —
    /// which the file-ordered fold and its same-file parent-nesting rule need.
    pub(super) fn auto_open_fragments_directly_in(
        &self,
        container: &[String],
    ) -> Vec<(Vec<String>, usize)> {
        self.auto_open_module_paths
            .iter()
            .filter(|(p, _)| is_directly_in(p, container))
            .cloned()
            .collect()
    }
}

/// A `type_qualified_cases` entry's payload: the case's handle and its
/// accessibility (`access_root_len`, #1000), keyed by the type-qualified path.
type QualifiedCaseExport = (ItemId, Option<usize>);

/// The per-file cross-file index contributions [`ProjectItems::extend_with`]
/// folds, derived from one file's [`ExportDecl`] list ([`Self::from_decls`]).
/// Each field mirrors one cross-file index; the derivation reproduces its
/// ordering and conservatism exactly (`docs/export-decl-model-plan.md` Stage 2's
/// derivation table).
///
/// The order-sensitive fields (`value_exports` history, the latest-wins
/// `type_qualified_cases` / `type_paths` insertion orders, the Compile-order
/// `auto_open_module_paths`) preserve decl order; the rest fold into a
/// `HashSet`/`HashMap`, so their order is irrelevant.
///
/// Its `PartialEq` is how [`FoldContribution`] compares a file's exports: two
/// files with equal derivations fold the same indices, whatever else differs
/// in their decls and items. A decl's `pos` enters only as its rank among the
/// file's positions ([`decl_ordinals`]), so an edit that moves declarations
/// without reordering them leaves the derivation equal.
/// The order-insensitive fields are compared as ordered `Vec`s, which is
/// conservative (a set-preserving reorder compares unequal) but sound, and for
/// the incremental fold's use — one file recomputed against its own prior
/// resolution — decl order is the file's own source order, unchanged by a
/// body-only edit.
#[derive(Debug, Default, PartialEq, Eq)]
struct FileExportIndices {
    value_exports: Vec<(DeclPath, ExportRecord)>,
    member_decls: Vec<DeclPath>,
    case_item_ids: Vec<ItemId>,
    attributed_value_ids: Vec<ItemId>,
    case_repr_roots: Vec<(ItemId, Vec<String>)>,
    active_pattern_shapes: Vec<(ItemId, ActivePatternShape)>,
    module_headers: Vec<DeclPath>,
    nested_module_paths: Vec<DeclPath>,
    augmentation_head_paths: Vec<DeclPath>,
    real_nested_modules: Vec<DeclPath>,
    namespace_paths: Vec<DeclPath>,
    modules_with_hidden_values: Vec<DeclPath>,
    opaque_hidden_value_modules: Vec<DeclPath>,
    opaque_cases: Vec<(DeclPath, bool)>,
    type_qualified_cases: Vec<(DeclPath, QualifiedCaseExport)>,
    type_paths: Vec<(DeclPath, ExportedTypeFacts)>,
    plain_union_case_ids: Vec<ItemId>,
    attributed_case_ids: Vec<(ItemId, CaseAttributes)>,
    attributed_module_item_ids: Vec<ItemId>,
    rejecting_case_names: Vec<String>,
    auto_open_module_paths: Vec<DeclPath>,
    namespace_shadow_names: Vec<(Vec<String>, String)>,
}

/// Where the names a hidden-value marker fears come from — the one question
/// [`ProjectItems::opaque_hidden_value_modules`] turns on, asked at every
/// marker push so a new marker kind cannot inherit an answer by accident.
#[derive(Clone, Copy)]
enum HiddenNames {
    /// Names the file itself declares in value space (a value, case, active
    /// pattern, `extern`). A paired signature gates every one of them: a
    /// name absent from the `.fsi` text provably cannot be exposed
    /// cross-file, so the per-name screen demotion covers this marker.
    SigDeclared,
    /// Names **borrowed** from elsewhere — an abbreviated type's static
    /// members, a module alias's target. A signature can declare the
    /// borrower without naming any of them, so no screen bounds this
    /// marker and every consumer must stay conservative.
    Borrowed,
}

/// Whether a possible union case ([`ExportDeclKind::OpaqueCase`]) is shadowed
/// in **expression** position, for every `open` of its container, by a value
/// of its name the same container declares: an `open` adds a module's values
/// after its tycons ([`fold_rank`]), so the value is what a bare use after the
/// `open` finds, whichever comes first in the source. Only a public value
/// counts, since a `private` one may be out of reach of the `open`; a case
/// does not, since a union case is a tycon's and ranks with this one. Pattern
/// position is untouched: an ordinary value is not in the pattern table, so
/// the case still takes the name there from any other union's.
pub(super) fn superseded_by_a_value(
    decls: &[ExportDecl],
    items: &[ExportedItem],
    case: &ExportDecl,
) -> bool {
    decls.iter().any(|d| {
        d.path == case.path
            && matches!(d.kind, ExportDeclKind::Item { item: Some(i), .. }
                if items[i].case.is_none() && items[i].access_root_len.is_none())
    })
}

/// Each position's top-level block ordinal within a file: the number of
/// top-level headers at or before it. An `open` of a path this file's blocks
/// declare adds them block by block (`open_member_order`). Every top-level
/// header pushes a header decl in source order ([`ExportDeclKind::Namespace`],
/// or a [`ExportDeclKind::Module`] with `header`), so the count is monotone in
/// the position, which is all an ordering needs. A header a paired
/// signature contributes ([`DeclPos::Signature`]) sorts after every own
/// position, so it is never counted.
pub(super) fn top_level_block_ordinals(decls: &[ExportDecl]) -> impl Fn(TextSize) -> usize + use<> {
    let starts: Vec<DeclPos> = decls
        .iter()
        .filter(|d| {
            matches!(
                d.kind,
                ExportDeclKind::Namespace | ExportDeclKind::Module { header: true, .. }
            )
        })
        .map(|d| d.pos)
        .collect();
    move |pos| starts.partition_point(|s| *s <= DeclPos::Own(pos))
}

/// Record `path` as a hidden-value module, filed by marker provenance.
fn push_hidden(fi: &mut FileExportIndices, path: DeclPath, names: HiddenNames) {
    if matches!(names, HiddenNames::Borrowed) {
        fi.opaque_hidden_value_modules.push(path.clone());
    }
    fi.modules_with_hidden_values.push(path);
}

/// [`push_hidden`] for `path`'s **container** (`path` minus its last
/// segment) — the derivation of the `note_hidden_value_module` markers whose
/// legacy path is `self.container_path`.
fn push_container_hidden(
    fi: &mut FileExportIndices,
    table: &NameTable,
    path: &DeclPath,
    names: HiddenNames,
) {
    if let Some(container) = path.parent(table) {
        push_hidden(fi, container, names);
    }
}

impl FileExportIndices {
    /// Derive the file's cross-file index contributions from its source-ordered
    /// [`ExportDecl`] list.
    fn from_decls(file: &FileSurface, names: &NameTable) -> Self {
        Self::derive(file, names, None)
    }

    /// Like [`Self::from_decls`], but for the **paired implementation of a
    /// signature file** (`docs/fsi-signature-restriction-plan.md` Stage 1).
    /// The signature restricts the file's cross-file surface, and Stage 1
    /// emits no signature identity to replace it, so the derivation:
    ///
    /// - **drops every value/case identity export** (`Item`,
    ///   `ActivePatternCase`) — a hidden member then falls through to a
    ///   merged referenced-assembly member exactly as FCS does (probe:
    ///   `Shared.bar` → the assembly), while a possibly-exposed one is
    ///   deferred by the screen ([`ProjectItems::sig_screened_path`]); each
    ///   dropped export marks its container hidden, so opens stay
    ///   conservative;
    /// - **keeps every defer-only shadow** (module headers, nested-module /
    ///   type / abbreviation / extern paths, hidden-value markers) — those
    ///   only ever withhold a commit;
    /// - **demotes type payloads to unprovable** (`(false,
    ///   SlotClass::Unknown)`): a signature can hide a representation
    ///   (opacity), so neither a case-completeness proof nor a slot-class
    ///   eviction verdict derived from the implementation may survive;
    /// - **honours the signature's `[<AutoOpen>]`** (conclusion 6): a header
    ///   root the signature attributes stays auto-open even when the
    ///   implementation header is bare, and signature-declared auto-open
    ///   nested modules join `auto_open_module_paths` (marked hidden, so the
    ///   fold's generation barrier fires for them).
    ///
    /// `trust_attribute_spellings` says whether a written attribute name is
    /// the attribute it spells (see [`ProjectItems::core_attribute_alias_declared`]).
    /// The signature's namespace-level names are enumerable only then; else
    /// every dropped identity marks its container hidden, as it would with no
    /// signature model at all.
    fn from_decls_screened(
        file: &FileSurface,
        names: &NameTable,
        screen: &SigScreen,
        trust_attribute_spellings: bool,
    ) -> Self {
        Self::derive(file, names, Some((screen, trust_attribute_spellings)))
    }

    fn derive(file: &FileSurface, names: &NameTable, screened: Option<(&SigScreen, bool)>) -> Self {
        let screen = screened.map(|(screen, _)| screen);
        let trust_attribute_spellings = screened.is_some_and(|(_, trust)| trust);
        let mut fi = Self {
            attributed_module_item_ids: file
                .exports
                .items
                .iter()
                .filter(|it| it.under_attributed_module)
                .map(|it| it.id)
                .collect(),
            rejecting_case_names: file
                .exports
                .items
                .iter()
                .filter(|it| {
                    it.is_case()
                        && (it.case_attributes.may_abandon_pattern() || it.under_attributed_module)
                })
                .map(|it| it.name.text(names).to_string())
                .collect(),
            ..Self::default()
        };
        let ordinals = decl_ordinals(&file.export_decls);
        for (decl, &ordinal) in file.export_decls.iter().zip(&ordinals) {
            if let Some(path) = decl.member_path(&file.exports.items, screen.is_some()) {
                fi.member_decls.push(path);
            }
            let anon = decl.anonymous_root;
            match &decl.kind {
                ExportDeclKind::Item {
                    item,
                    type_qualified,
                } => match item {
                    // Signature-restricted: the implementation's OWN
                    // value/case identity is dropped, and the container is
                    // marked hidden — it holds names the boundary no longer
                    // enumerates. A **signature-derived** identity
                    // (`ExportDef::Sig`, Stage 2) is exactly what replaces
                    // the dropped surface, so it survives into the ordinary
                    // export arm below.
                    Some(item_idx)
                        if let Some(screen) = screen
                            && matches!(file.exports.items[*item_idx].def, ExportDef::Own(_)) =>
                    {
                        // Directly under a namespace the signature names
                        // every bare value it exposes there, so the screen's
                        // own name list ([`SigScreen::namespace_unexported_names`],
                        // pushed below) replaces the per-item marker.
                        let in_sig_namespace = trust_attribute_spellings
                            && decl.path.parent(names).is_some_and(|container| {
                                screen.namespaces.contains(&container.spell(names))
                            });
                        if !in_sig_namespace {
                            push_container_hidden(
                                &mut fi,
                                names,
                                &decl.path,
                                HiddenNames::SigDeclared,
                            );
                        }
                    }
                    Some(item_idx) => {
                        let it = &file.exports.items[*item_idx];
                        if let Some(path) = &it.qualified {
                            // An item's qualified path is its declaration's,
                            // and ends in the name it publishes.
                            debug_assert!(
                                *path == decl.path,
                                "an item's qualified path {:?} is not its declaration's {:?}",
                                path.spell(names),
                                decl.path.spell(names)
                            );
                            debug_assert_eq!(
                                path.last(names),
                                Some(it.name.text(names)),
                                "an item's qualified path does not end in its name"
                            );
                            fi.value_exports.push((
                                decl.path.clone(),
                                ExportRecord {
                                    id: it.id,
                                    access_root_len: it.access_root_len,
                                    is_case: it.is_case(),
                                    // A value-namespace item (`let` value or a
                                    // value-live union/exception case) is never
                                    // pattern-only — that is the AP-case branch below.
                                    pattern_only: false,
                                    rank: fold_rank(it.case),
                                    union_case_ordinal: (matches!(
                                        it.case,
                                        Some(CaseKind::Union { .. })
                                    ) && matches!(it.def, ExportDef::Own(_)))
                                    .then_some(ordinal),
                                },
                            ));
                        }
                        if it.is_case() {
                            fi.case_item_ids.push(it.id);
                        }
                        if matches!(it.case, Some(CaseKind::Union { .. }))
                            && !it.case_attributes.may_abandon_pattern()
                        {
                            fi.plain_union_case_ids.push(it.id);
                        }
                        if it.case_attributes != CaseAttributes::default() {
                            fi.attributed_case_ids.push((it.id, it.case_attributes));
                        }
                        if it.attributed {
                            fi.attributed_value_ids.push(it.id);
                        }
                        if let Some(root) = &it.repr_access_root {
                            fi.case_repr_roots.push((it.id, root.clone()));
                        }
                        if let Some(tq) = type_qualified {
                            // The type-qualified case index is gated on the case's
                            // accessibility (#1000); its `access_root_len` equals the
                            // item's own (both are `export_access_root_len(type_is_private)`
                            // at every producer), so read it from the referenced item.
                            fi.type_qualified_cases
                                .push((tq.clone(), (it.id, it.access_root_len)));
                        }
                    }
                    None => {
                        // Anonymous-root non-RQA union / exception case: no
                        // `ExportedItem`, only the container's hidden-value marker
                        // (plan pitfall 1). Such a decl is produced solely by
                        // `export_case` under an anonymous root.
                        debug_assert!(
                            anon,
                            "an Item decl with no ExportedItem must be anonymous-root"
                        );
                        push_container_hidden(&mut fi, names, &decl.path, HiddenNames::SigDeclared);
                    }
                },
                ExportDeclKind::Type { info, auto_open } => {
                    if !anon {
                        fi.nested_module_paths.push(decl.path.clone());
                        if let Some((cases_enumerable, slot)) = info {
                            // Signature-restricted: the signature may declare
                            // the type opaquely (or not at all), so neither
                            // the implementation's case-completeness proof
                            // nor its slot class may survive — both could
                            // turn a defer into a wrong commit. The path
                            // itself stays (a defer-only shadow).
                            // Its declaration order goes with them: the
                            // signature's order is what an `open` reads.
                            let facts = if screen.is_some() {
                                (false, TypeSlot::UNKNOWN, None)
                            } else {
                                (*cases_enumerable, *slot, Some(ordinal))
                            };
                            fi.type_paths.push((decl.path.clone(), facts));
                        }
                    }
                    if *auto_open {
                        // A `[<AutoOpen>]` type marks its container hidden (fires
                        // under an anonymous root too — the legacy call is unguarded).
                        // The names it publishes are the *type's* members, and an
                        // abbreviation borrows them from the abbreviated type, so a
                        // paired signature's text need not mention them: the marker
                        // is unbounded even under a screen (fsc-probed 2026-07-25 —
                        // `[<AutoOpen>] type Alias = Target.T` in both halves makes
                        // a bare `asmOnly` after the open bind `Target.T.asmOnly`,
                        // not the colliding referenced-assembly member; inherited
                        // statics do not forward, but the decl does not distinguish
                        // an abbreviation, so every auto-open type declines).
                        //
                        // Under a screen the *signature's* verdict is what FCS
                        // honours, and it arrives via
                        // [`SigScreen::auto_open_type_containers`]; this marker
                        // then only adds an over-defer for an attribute F#
                        // ignores (impl-only), which is kept deliberately as a
                        // backstop against a gap in that collection — the class
                        // that produced two findings in this slice's review.
                        push_container_hidden(&mut fi, names, &decl.path, HiddenNames::Borrowed);
                    }
                }
                ExportDeclKind::TypeAugmentation => {
                    if !anon {
                        fi.augmentation_head_paths.push(decl.path.clone());
                    }
                }
                ExportDeclKind::Module {
                    header,
                    auto_open,
                    private,
                } => {
                    if !anon {
                        if *header {
                            fi.module_headers.push(decl.path.clone());
                        } else {
                            fi.real_nested_modules.push(decl.path.clone());
                            fi.nested_module_paths.push(decl.path.clone());
                        }
                        // The signature's `[<AutoOpen>]` verdict is
                        // authoritative in **both** directions (conclusion 6
                        // + probe 2026-07-18: an implementation-only
                        // attribute is ignored by FCS — the bare use is
                        // FS0039). For a screened file the implementation's
                        // own flag is therefore discarded: a root the
                        // signature attributes is auto-open (even with a
                        // bare impl header), any other module publishes
                        // none.
                        let effective_auto_open = match screen {
                            None => *auto_open,
                            Some(s) => s
                                .roots
                                .iter()
                                .any(|r| r.auto_open && decl.path.spells(names, &r.path)),
                        };
                        if effective_auto_open && !*private {
                            fi.auto_open_module_paths.push(decl.path.clone());
                        }
                    }
                }
                ExportDeclKind::ModuleAbbrev => {
                    if !anon {
                        fi.nested_module_paths.push(decl.path.clone());
                        // A module abbreviation is **file-local**: no other
                        // file's `open` can see the alias, let alone reach the
                        // target's contents through it (fsc-probed — an
                        // outside open past one still binds the colliding
                        // assembly member), so it borrows nothing across the
                        // boundary this classification is about. The same-file
                        // half is handled at the open itself, which
                        // canonicalises a resolvable alias to its target.
                        push_hidden(&mut fi, decl.path.clone(), HiddenNames::SigDeclared);
                    }
                }
                ExportDeclKind::ExceptionTycon => {
                    if !anon {
                        fi.nested_module_paths.push(decl.path.clone());
                    }
                }
                ExportDeclKind::OpaqueCase => {
                    let superseded =
                        superseded_by_a_value(&file.export_decls, &file.exports.items, decl);
                    fi.opaque_cases.push((decl.path.clone(), superseded));
                }
                ExportDeclKind::Extern { shadow } => {
                    if !anon && let Some(shadow) = shadow {
                        fi.nested_module_paths.push(shadow.clone());
                    }
                    // The hidden marker is recorded unconditionally (the legacy
                    // `note_hidden_value_module` call is unguarded), on the
                    // container — which is `decl.path` itself for an `Extern`.
                    // The name is the file's own: a signature must declare it as
                    // a `val` for the `extern` to be reachable cross-file.
                    push_hidden(&mut fi, decl.path.clone(), HiddenNames::SigDeclared);
                }
                ExportDeclKind::Namespace => {
                    fi.namespace_paths.push(decl.path.clone());
                }
                ExportDeclKind::ActivePatternCase { item, shape } => match item {
                    // As for `Item`: only the implementation's own identity
                    // is dropped (a signature never produces an AP case in
                    // Stage 2, but the guard stays symmetric).
                    Some(item_idx)
                        if screen.is_some()
                            && matches!(file.exports.items[*item_idx].def, ExportDef::Own(_)) =>
                    {
                        push_container_hidden(&mut fi, names, &decl.path, HiddenNames::SigDeclared);
                    }
                    Some(item_idx) => {
                        // Stage 3a: the AP case rides `value_exports` as a
                        // **pattern-only** case record (`is_case = true`,
                        // `pattern_only = true`), so it inherits the constructor
                        // namespace's Compile-order provenance and accessibility
                        // recovery exactly as a union case does — the value-namespace
                        // queries exclude it via `pattern_only`, so a bare
                        // expression-position use stays FS0039. It also enters
                        // `case_item_ids` (a cross-file `Item` classifies as a case)
                        // and the `active_pattern_shapes` side map (the recognizer
                        // shape for the use-site split). Its container is **not**
                        // marked hidden — the case is now enumerable, the narrowed AP
                        // hidden trigger; a container hidden for another reason keeps
                        // that reason's own marker.
                        let it = &file.exports.items[*item_idx];
                        fi.value_exports.push((
                            decl.path.clone(),
                            ExportRecord {
                                id: it.id,
                                access_root_len: it.access_root_len,
                                is_case: true,
                                pattern_only: true,
                                rank: ACTIVE_PATTERN_RANK,
                                union_case_ordinal: None,
                            },
                        ));
                        fi.case_item_ids.push(it.id);
                        fi.active_pattern_shapes.push((it.id, *shape));
                    }
                    None => {
                        // Anonymous root: no cross-file handle, so keep today's
                        // conservative hidden-value marker for the container.
                        push_container_hidden(&mut fi, names, &decl.path, HiddenNames::SigDeclared);
                    }
                },
            }
        }
        if let Some(screen) = screen {
            // Every constrained root is hidden-valued: the signature may
            // expose members Stage 1 does not enumerate, so opens of the
            // root must shadow conservatively (the generation bump) even
            // when the implementation's own decls produced no marker.
            for root in &screen.roots {
                push_hidden(
                    &mut fi,
                    DeclPath::new(names, &root.path),
                    HiddenNames::SigDeclared,
                );
            }
            // The bare names the signature exposes under a namespace without
            // an exported identity shadow by name.
            fi.namespace_shadow_names
                .extend(screen.namespace_unexported_names.iter().cloned());
            // Signature-declared `[<AutoOpen>]` nested modules (conclusion 6)
            // — auto-open even when the implementation carries no attribute,
            // and hidden so the namespace fold's barrier fires for them.
            for path in &screen.auto_open_nested {
                let path = DeclPath::new(names, path);
                fi.auto_open_module_paths.push(path.clone());
                push_hidden(&mut fi, path, HiddenNames::SigDeclared);
            }
            // A signature-declared `[<AutoOpen>]` type publishes members the
            // signature text need not name, and its verdict does not depend on
            // the implementation carrying the attribute — so the marker comes
            // from the screen rather than the implementation's own decl.
            for path in &screen.auto_open_type_containers {
                push_hidden(&mut fi, DeclPath::new(names, path), HiddenNames::Borrowed);
            }
        } else {
            // No signature bounds this file's surface, so nothing name-screens
            // what *any* of its markers fear: all of them are opaque
            // ([`ProjectItems::opaque_hidden_value_modules`]) — a superset of
            // the name-borrowing ones already pushed above.
            fi.opaque_hidden_value_modules
                .clone_from(&fi.modules_with_hidden_values);
        }
        fi
    }
}

/// Whether `path` is a **direct child** of `namespace` (exactly one segment
/// deeper). The one definition of "an auto-open module directly in this
/// namespace" — the exact-namespace-only rule (never ancestors: F# `open N`
/// imports only `N`'s direct members) that both the same-file walk and the
/// cross-file [`ProjectItems`] check share, so they cannot drift apart.
pub(super) fn is_directly_in(path: &[String], namespace: &[String]) -> bool {
    path.len() == namespace.len() + 1 && path.starts_with(namespace)
}

/// Whether a reference at `site` (its enclosing container path) can **access**
/// an export at `path` with access-root `access_root_len` (see
/// [`ExportedItem::access_root_len`]): a public export (`None`) always; a
/// restricted one (`Some(k)`) only when `site` lies within the export's
/// `k`-segment access-root prefix — F#'s `private` visibility, inherited from
/// the declaring value/type/module and oracle-pinned. `k` is always a valid
/// prefix length of `path` (the access-root is a proper prefix — a container).
/// What an `open` of a module path binds of the earlier files' exports
/// directly under it ([`ProjectItems::direct_children`]).
#[derive(Debug, Default)]
pub(super) struct DirectChildren {
    /// The value each name binds in expression position, in the order the
    /// names were first exported ([`ProjectItems::direct_value_children`]).
    pub(super) values: Vec<(String, ItemId)>,
    /// The case each name binds in pattern position, in the same order
    /// ([`ProjectItems::direct_constructor_children`]).
    pub(super) ctors: Vec<(String, ItemId)>,
    /// The names that export an attributed value accessible from the site, a
    /// maybe-literal that contests the pattern namespace
    /// ([`ProjectItems::module_value_may_be_constant_pattern`]).
    pub(super) constant_patterns: HashSet<String>,
}

pub(super) fn accessible_from(
    access_root_len: Option<usize>,
    path: &[String],
    site: &[String],
) -> bool {
    match access_root_len {
        None => true,
        Some(k) => site.starts_with(&path[..k]),
    }
}

/// A **project-global** handle for a top-level binding (a value/function a
/// module exports). A [`Resolution::Item`] points here, whether the binding is
/// in this file or an earlier Compile-order file.
///
/// Ids are assigned in Compile order: each file's items occupy a contiguous
/// range starting at the running [`ProjectItems`] count, so a handle is unique
/// across the whole project. Reach the underlying [`Def`] through
/// [`ResolvedProject::item_def`] (cross-file aware) or, for a file's own items,
/// [`ResolvedFile::resolved_def`] — never by indexing, so the contiguous-range
/// scheme stays an implementation detail. A single-file caller numbers from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemId(u32);

impl ItemId {
    pub(super) fn new(index: usize) -> Self {
        ItemId(u32::try_from(index).expect("more than u32::MAX items in one project"))
    }

    pub(super) fn index(self) -> usize {
        self.0 as usize
    }
}

/// Whether a type definition's name enters FCS's unqualified-name slot
/// (`eUnqualifiedItems`). `AddPartsOfTyconRefToNameEnv` adds a tycon there
/// only when it "may have construction": class types, struct types (enums and
/// `[<Struct>]` unions/records included — `isStructTy`), and feature-gated
/// delegates. Unions, records, and interfaces never enter. Decides whether a
/// later type EVICTS a same-named definite value from the slot — probes
/// M20a–M20o, `docs/project-type-member-plan.md` §5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlotClass {
    /// Provably enters the slot: an enum, a `[<Struct>]`-attributed
    /// union/record (probe M20m), or an object model that is class- or
    /// struct-kinded (explicitly, or via a primary constructor).
    Evicts,
    /// Provably never enters: a plain union (M20k), record (M20l), or an
    /// explicit interface (M20o).
    Keeps,
    /// Statically undecidable: an abbreviation (FCS chases its target —
    /// `type C = int` evicts, a union target keeps; probe M20n), a delegate
    /// (langversion-gated), an unspecified-kind object model (F# infers
    /// class vs interface from the members), or a bodyless/inline-IL repr.
    /// A contest against one defers.
    Unknown,
}

/// An exported type's claim on FCS's unqualified slot, as seen from wherever
/// an `open` of its container is written.
///
/// FCS's `open` adds only the types accessible at the `open`
/// (`AddModuleOrNamespaceContentsToNameEnv` filters them by
/// `IsEntityAccessible`), so a `type private C` evicts a same-named value from
/// a site under its container and from nowhere else. The class is therefore
/// stored as declared, with the access root beside it, and each reader asks
/// from its own site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TypeSlot {
    /// The class the type has wherever it is accessible.
    pub(super) class: SlotClass,
    /// The type's access root as a prefix length of its own path, as
    /// [`ExportedItem::access_root_len`]: `None` when public or `internal`,
    /// `Some(k)` when a `private` (its own, or an enclosing module's) confines
    /// it to code under `path[..k]`.
    pub(super) access_root_len: Option<usize>,
}

impl TypeSlot {
    /// A slot nothing is known about: undecidable class, accessible everywhere.
    pub(super) const UNKNOWN: TypeSlot = TypeSlot {
        class: SlotClass::Unknown,
        access_root_len: None,
    };

    /// Whether an `open` written in `site` brings the type declared directly
    /// in `container` into scope. An access root is a prefix of the type's
    /// path short of the type itself, so of its container.
    fn accessible_in(self, container: &[String], site: &[String]) -> bool {
        self.access_root_len.is_none_or(|k| {
            debug_assert!(
                k <= container.len(),
                "an access root is a proper prefix of the type's path"
            );
            site.starts_with(&container[..k])
        })
    }

    /// The class an `open` written in `site` sees: [`SlotClass::Keeps`] when
    /// that `open` does not bring the type at all.
    pub(super) fn class_at(self, path: &[String], site: &[String]) -> SlotClass {
        let (_, container) = path.split_last().expect("a type's path names the type");
        self.class_in(container, site)
    }

    /// [`Self::class_at`] for the type declared directly in `container`.
    pub(super) fn class_in(self, container: &[String], site: &[String]) -> SlotClass {
        if self.accessible_in(container, site) {
            self.class
        } else {
            SlotClass::Keeps
        }
    }

    /// The class an `open` in scope at `site` sees when where it was written
    /// is not recorded. Every such `open` was written in `site` or one of its
    /// ancestors no shallower than `namespace` (the enclosing namespace), so a
    /// type accessible from `namespace` is seen by any of them and one
    /// inaccessible from `site` by none; in between it depends on the `open`,
    /// and a contest against it is undecidable. The type is declared directly
    /// in `container`.
    pub(super) fn class_through_scoped_open_in(
        self,
        container: &[String],
        namespace: &[String],
        site: &[String],
    ) -> SlotClass {
        debug_assert!(
            site.starts_with(namespace),
            "a site lies in its enclosing namespace"
        );
        if self.class == SlotClass::Keeps || self.accessible_in(container, namespace) {
            self.class
        } else if !self.accessible_in(container, site) {
            SlotClass::Keeps
        } else {
            SlotClass::Unknown
        }
    }
}

/// An earlier file's exported type, as [`ProjectItems::type_paths`] holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ExportedTypePath {
    /// Whether every case the type owns is indexed (see
    /// [`ProjectItems::type_paths`]).
    pub(super) cases_enumerable: bool,
    pub(super) slot: TypeSlot,
    /// The declaring file's Compile-order index.
    pub(super) file: usize,
    /// Where the declaration sits among its file's declarations, when the
    /// implementation is what an `open` reads (no signature screens it): see
    /// [`Self::order`].
    pub(super) ordinal: Option<u32>,
}

impl ExportedTypePath {
    /// Where an `open` of its container adds the type, relative to the
    /// container's other types: its `(file, offset)`. FCS's `open` adds a
    /// module's or namespace's types, each with its union cases, in
    /// declaration order, fragment by fragment in Compile order
    /// (`AddModuleOrNamespaceContentsToNameEnv`), so this orders it against
    /// [`ProjectItems::union_case_order`]. `None` when a signature screens
    /// the type, whose order is then the signature's.
    pub(super) fn order(&self) -> Option<DeclOrder> {
        Some((self.file, self.ordinal?))
    }
}

/// What a file's index records of one exported type: whether its cases are
/// enumerable, its [`TypeSlot`], and its declaration ordinal (see
/// [`ExportedTypePath`]).
type ExportedTypeFacts = (bool, TypeSlot, Option<u32>);

/// One declaration a file contributes to the cross-file boundary, in source
/// order (`docs/export-decl-model-plan.md` Stage 2). A single per-file
/// `Vec<ExportDecl>` is the currency [`ProjectItems::extend_with`] folds; every
/// cross-file index derives from it, replacing the earlier per-feature parallel
/// export fields.
///
/// **`path` is per-kind** (see [`ExportDeclKind`] for what it means for each):
/// for most kinds it is the declaration's own qualified path (its container
/// segments followed by its own name); for [`ExportDeclKind::Extern`] it is the
/// *container* (the hidden path), with the function name carried in the kind;
/// and for [`ExportDeclKind::Namespace`] it is the namespace prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ExportDecl {
    /// Qualified path — per-kind meaning (see the type docs and [`ExportDeclKind`]).
    pub(super) path: DeclPath,
    /// Source position of the declaring occurrence (start), and which file's
    /// text it is a position in. The derivation reads it only as a rank
    /// ([`decl_ordinals`]).
    pub(super) pos: DeclPos,
    /// Whether the declaration sits under an anonymous top-level module
    /// ([`Resolver::anonymous_root`](super::state::Resolver)). Such declarations are
    /// not cross-file-addressable (the export writers are guarded `!anonymous_root`),
    /// but some facts still cross the boundary — a hidden-value marker for an
    /// anonymous-root union/exception case. Recording every decl with the flag
    /// keeps the derivations faithful without losing that information (plan pitfall 1).
    pub(super) anonymous_root: bool,
    pub(super) kind: ExportDeclKind,
}

/// Where an [`ExportDecl`] was declared: a position in the file whose surface
/// holds it, or, for a decl a paired implementation's slot appends
/// ([`FileSurface::append_signature_exports`]), a position in its signature.
/// Positions of the two origins are in different texts, so they are never
/// compared as offsets: the derived order puts every `Own` before every
/// `Signature` (what [`decl_ordinals`] relies on).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum DeclPos {
    Own(TextSize),
    Signature(TextSize),
}

/// How many declarations of one member name a container makes, as far as the
/// walk can see ([`Resolver::member_declarations`](super::state::Resolver::member_declarations)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MemberDeclarations {
    /// Every declaration, of every kind [`ExportDecl::member_path`] counts.
    pub(super) count: usize,
    /// Whether they all sit in one Compile-order file (vacuously true for
    /// none).
    pub(super) one_file: bool,
}

/// What a module-qualified member reference reads as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum QualifiedMember {
    /// It binds this item.
    Bound(ItemId),
    /// The container declares the name, but which declaration FCS binds is
    /// not modelled: the reference must defer, and no other reading of the
    /// path may commit in its place.
    Declined,
    /// The container exports nothing of the name accessible here.
    Absent,
}

impl ExportDecl {
    /// The path (container + name) of the **value- or constructor-space
    /// member** this declaration adds to its container, if it adds one: a
    /// value, a union case (`[<RequireQualifiedAccess>]` or not), an
    /// `exception` constructor, an active-pattern case, a possible case
    /// (`type T = X`) or an `extern`. These are every declaration a
    /// module-qualified reference `Container.Name` can bind in expression or
    /// pattern position, so their count per path is what
    /// [`Resolver::member_declarations`](super::state::Resolver::member_declarations) reports. A type, module or
    /// exception *tycon* names something a dotted path reaches through, not
    /// such a member, and an anonymous-root declaration has no cross-file
    /// path.
    ///
    /// `items` is the declaring file's [`FileSurface::exports`]`.items`;
    /// `screened` says the file is a signature's paired implementation, whose
    /// own identities the signature replaces (so they are not counted twice
    /// beside the signature-derived ones).
    pub(super) fn member_path(&self, items: &[ExportedItem], screened: bool) -> Option<DeclPath> {
        if self.anonymous_root {
            return None;
        }
        match &self.kind {
            // An enum field is reached only through its type (`M.E.A`), so it
            // is no member of the container.
            ExportDeclKind::Item {
                item: Some(idx), ..
            } if items[*idx].case == Some(CaseKind::Enum) => None,
            ExportDeclKind::Item {
                item: Some(idx), ..
            }
            | ExportDeclKind::ActivePatternCase {
                item: Some(idx), ..
            } => (!screened || !matches!(items[*idx].def, ExportDef::Own(_)))
                .then(|| self.path.clone()),
            ExportDeclKind::OpaqueCase => Some(self.path.clone()),
            ExportDeclKind::Extern { shadow } => shadow.clone(),
            ExportDeclKind::Item { item: None, .. }
            | ExportDeclKind::ActivePatternCase { item: None, .. }
            | ExportDeclKind::Type { .. }
            | ExportDeclKind::TypeAugmentation
            | ExportDeclKind::Module { .. }
            | ExportDeclKind::ModuleAbbrev
            | ExportDeclKind::ExceptionTycon
            | ExportDeclKind::Namespace => None,
        }
    }
}

/// The typed payload of an [`ExportDecl`]. Each variant corresponds to a
/// declaration nature and drives a documented set of derivations in
/// [`ProjectItems::extend_with`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ExportDeclKind {
    /// A value-namespace item — a `let` value, a non-RQA union case, or an
    /// `exception` constructor. `path` = container + name.
    ///
    /// `item` indexes [`FileSurface::exports`]`.items` — the stored
    /// [`ExportedItem`] this decl mirrors, from which `value_exports` /
    /// `case_item_ids` derive. It is `None` for an **anonymous-root** union/enum
    /// exception case, where [`export_case`](super::Resolver::export_case) creates no
    /// `ExportedItem`; such a decl exists only to carry the hidden-value marker for
    /// its container (plan pitfall 1).
    Item {
        item: Option<usize>,
        /// The case's *type-qualified* export path (`[container.., Type, Case]`),
        /// threaded by [`export_type_qualified_case`](super::Resolver::export_type_qualified_case)
        /// for a non-RQA union case, an RQA union case, or an enum case; `None` for
        /// an ordinary value or an `exception` constructor. Feeds `type_qualified_cases`.
        type_qualified: Option<DeclPath>,
    },
    /// A `type` name. `path` = container + name segment(s).
    ///
    /// `info` is `Some((cases_enumerable, slot))` for a genuine (single-ident)
    /// type definition — which feeds `type_paths`, keyed by `path`; it is `None`
    /// for a dotted abbreviation head, which records only the conflated
    /// nested-module shadow. `auto_open` marks a `[<AutoOpen>]` type, whose
    /// container is hidden.
    Type {
        info: Option<(bool, TypeSlot)>,
        auto_open: bool,
    },
    /// A `type … with` **augmentation** head. `path` = container + the head's
    /// name segment(s) — the same conflated form [`Self::Type`] records, and for
    /// a namespace-rooted bare head (`namespace Demo` ▸ `type Calc with …`) it is
    /// exactly the augmented type's own path.
    ///
    /// Feeds [`ProjectItems::augmentation_head_paths`] rather than
    /// `nested_module_paths`, because an augmentation head declares no type: see
    /// [`Lexical::augmentation_head_locals`](crate::resolve::lexical::Lexical::augmentation_head_locals)
    /// for why the value namespace still has to honour it and the type namespace
    /// must not.
    TypeAugmentation,
    /// A module. `path` = the module's full path. `header` distinguishes a
    /// top-level `module`/`namespace`-rooted header (feeds `module_headers`) from a
    /// nested `module X = …` (feeds `real_nested_modules`). `auto_open` / `private`
    /// carry the `[<AutoOpen>]` and `module private` bits so
    /// `auto_open_module_paths` derives (non-private auto-open modules only).
    Module {
        header: bool,
        auto_open: bool,
        private: bool,
    },
    /// A module abbreviation `module P = Target`. `path` = container + P — both
    /// its nested-module shadow path and its hidden-value path.
    ModuleAbbrev,
    /// An `exception E` constructor's tycon-side presence. `path` = container + E.
    /// The value-namespace constructor is a separate [`Self::Item`] record.
    ExceptionTycon,
    /// An `extern` declaration. `path` = the *container* (its hidden-value path,
    /// recorded unconditionally). `shadow` = `path` extended by the function-name
    /// segments, the nested-module shadow path; `None` for a nameless recovery
    /// node, which records none (matching the legacy
    /// [`record_project_name_shadow`](super::Resolver::record_project_name_shadow) guard).
    Extern { shadow: Option<DeclPath> },
    /// The union case `type T = X` may declare
    /// (`TyconCoreAbbrevThatIsReallyAUnion`), which the walk does not intern,
    /// when `T` does not require qualified access. `path` = container + `X`.
    /// Unlike an `extern`'s, it hides no other name: an `open` of the container
    /// declines exactly `X` ([`ProjectItems::opaque_cases`]), in pattern
    /// position always and in expression position unless a value of the name
    /// outranks it ([`superseded_by_a_value`]).
    OpaqueCase,
    /// A `namespace` header ancestor prefix. `path` = the prefix.
    Namespace,
    /// A module-level active-pattern case (Stage 3a). `path` = container + case
    /// name. AP cases are **pattern-namespace-only** — a bare use in expression
    /// position is FS0039 — so, unlike a value-namespace case, they never enter
    /// [`value_exports`](ProjectItems::value_exports); they enter the dedicated
    /// [`active_pattern_shapes`](ProjectItems::active_pattern_shapes)
    /// index (carrying the recognizer `shape`, so a cross-file *parameterized* use
    /// splits its arguments exactly as a same-file one does) and
    /// [`case_item_ids`](ProjectItems::case_item_ids).
    ///
    /// `item` indexes [`FileSurface::exports`]`.items` — the AP case's own
    /// [`ExportedItem`] (with `qualified: None`, so value-namespace queries never
    /// see it; its `def` is the per-case recognizer-span use, so a cross-file
    /// `Resolution::Item` points go-to-def at the recognizer). It is `None` under
    /// an **anonymous root** (no cross-file handle), where the decl falls back to
    /// today's hidden-value marker for its container.
    ActivePatternCase {
        item: Option<usize>,
        shape: ActivePatternShape,
    },
}

/// Why a use was left unresolved-but-not-an-error. Every variant is honest
/// "say nothing" territory (D5): the LSP shows no go-to-definition and no
/// diagnostic. More reasons (member access needing inference, etc.) arrive
/// with their producers in later phases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeferredReason {
    /// A single-segment name not bound by any in-file scope. It may resolve to
    /// an opened namespace or a referenced assembly once those environments
    /// exist (Phase 2); until then we decline to guess.
    UnboundName,
    /// The qualified / member tail of a dotted path (`a.B`, `M.N.x`): resolving
    /// the segments after the first needs the receiver's type (Phase 3) or the
    /// module / assembly environment (Phase 2).
    QualifiedAccess,
    /// A **type-position** name we decline to resolve because a shadow is
    /// *possible* but we cannot pin it: an opaque / unmodelled `open` could
    /// supply a type of this name, the path is project-shadowed, or several
    /// distinct opens match ambiguously. Recorded so a consumer can distinguish
    /// "maybe shadowed — defer" from a name that genuinely resolves to nothing
    /// (left unrecorded), which means no shadow is possible. Inference reads this
    /// to type a primitive-alias annotation soundly (only at the unrecorded
    /// signal); see `docs/sema-phase3-impl-plan.md` (R1).
    ShadowableType,
    /// A name that **did** resolve into a referenced assembly, or to a
    /// declaration of the use's own file that an `open` in scope follows,
    /// demoted because the env's projection is incomplete: some DLL is present
    /// that it could not read at all ([`AssemblyEnv::identities_incomplete`]).
    /// The missing DLL may declare a namesake that the `open` brings in over
    /// the file's own declaration.
    ///
    /// Nothing read out of the assemblies is provably unshadowed in that state.
    /// The missing DLL could declare a type that collides with the one we
    /// reached, could carry an assembly-level `[<AutoOpen>]` bringing names into
    /// the namespace we resolved through, and could itself be the CCU a pickled
    /// reference names. None of that is visible to a resolver that never saw it,
    /// so no per-name test can rule it out — the uncertainty is wholesale, and
    /// so is the decline.
    ///
    /// The contract in that state, so a consumer can rely on it: **sema commits
    /// to no assembly-rooted resolution**, on any of the three surfaces that
    /// record one, and to no declaration of the use's own file that an `open`
    /// in scope follows. Inference's *types* are a stated gap, not part of the
    /// guarantee — see `Gen::finish` for what still leaks and what closing it
    /// would take.
    ///
    /// Distinct from the other reasons because its cause is *environmental*: the
    /// user's code is fine and a name that would otherwise resolve is being
    /// declined, which is worth saying out loud rather than reporting as an
    /// ordinary unresolved qualified access.
    IncompleteAssemblies,
}

/// How a name use resolves. A closed, inspectable value (not a callback), per
/// "data descriptions over behavioural abstractions".
///
/// [`Resolution::Unresolved`] is the single error-eligible variant (D5),
/// reserved for Phase 4 diagnostics — never produced here, but the property
/// tests assert we never do, which is why it earns its place now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Resolution {
    /// A binding in this file's scope tree that is *not* a top-level export — a
    /// function/lambda parameter or a `match`-clause local.
    Local(DefId),
    /// A top-level module binding (this file, or an earlier Compile-order one).
    Item(ItemId),
    /// A declaration an **earlier** Compile-order file places (a type, the
    /// one kind so far), by that file's Compile index and the declaration's
    /// position among those the file places (`FileSurface::placed_decls`),
    /// which an edit elsewhere in the file does not move. A use of the
    /// file's own declaration is [`Self::Local`];
    /// [`ResolvedProject::item_def`] maps this one to its definition.
    EarlierFileDecl { file: u32, index: u32 },
    /// A type/module in a referenced assembly (the type a qualified path roots
    /// at, e.g. `Console` in `System.Console.WriteLine`).
    Entity(EntityHandle),
    /// A member of a referenced-assembly type (`WriteLine` in
    /// `System.Console.WriteLine`).
    Member {
        parent: EntityHandle,
        idx: MemberIndex,
    },
    /// A case of a referenced-assembly F# union (`Some` in `Some 1`, `Ok` in
    /// `| Ok x ->`), named by the union and the case's position in its
    /// published case list. FCS reports such a use as the union case itself —
    /// an `FSharpUnionCase`, not the union type and not a carrier class — so
    /// this is its own variant rather than an [`Self::Entity`] of either.
    UnionCase {
        union: EntityHandle,
        case: UnionCaseIndex,
    },
    /// In scope-shape but not resolvable yet; never an error (D5).
    Deferred(DeferredReason),
    /// Genuinely absent from every scope and import we model. The only
    /// error-eligible variant; not produced until Phase 4.
    Unresolved,
}

impl Resolution {
    /// This resolution with an **assembly-rooted** reading — the variants
    /// that name something in a referenced assembly — demoted to
    /// [`DeferredReason::IncompleteAssemblies`]. Everything else is returned
    /// unchanged: a decline is already a decline, and a project declaration
    /// an assembly could shadow (one an `open` follows) was declined where it
    /// was used (`Resolver::withheld`), since that turns on the use's place.
    ///
    /// The single definition of what the seal *does*, so the phases that apply
    /// it (`Resolver::finish` for its two maps, inference's for its one) cannot
    /// drift apart on which variants count. Callers decide *whether* to seal, by
    /// asking [`AssemblyEnv::identities_incomplete`]; **any future map of
    /// `Resolution` must be swept the same way**, since a consumer reading it
    /// would otherwise see a claim the rest of the file has withdrawn.
    pub(crate) fn sealed_under_incomplete_projection(self) -> Resolution {
        match self {
            Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. } => {
                Resolution::Deferred(DeferredReason::IncompleteAssemblies)
            }
            other => other,
        }
    }
}

/// **Which guard** declined a name use — one variant per branch that already
/// exists in the two assembly precedence walks, named after the predicate that
/// guards it.
///
/// [`DeferredReason`] says what *kind* of decline a consumer is looking at, for
/// a consumer deciding what to tell a user. This says which of the resolver's
/// many guards produced it, for a consumer deciding whether a change moved the
/// right ones. `decide_type_path` alone has a dozen distinct `Deferred`
/// branches; without this they are one indistinguishable outcome, and the only
/// way to price a change to the precedence ladder is to disable one guard at a
/// time and re-run a whole-project differential.
///
/// The enumeration is kept **total by the compiler**, not by discipline:
/// `TypePathResolution::Deferred` carries one, so a decline site added later
/// cannot compile without naming its cause. That is what makes the census
/// trustworthy as the resolver grows.
///
/// Purely diagnostic — see [`ResolvedFile::decline_site`]. Nothing in the
/// resolver reads a cause back to make a decision, and a `Resolution` is
/// identical whether or not a cause was recorded beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeclineCause {
    /// A same-file `[<AutoOpen>]` module opened a type of this name into scope,
    /// with no later same-container `type` outranking it.
    SameFileAutoOpenType,
    /// A single-segment name whose in-file type definition is not the only
    /// one in scope at its arity, so FCS may bind another: the enclosing
    /// containers declare the name twice at that arity (FCS binds the first
    /// of a same-scope pair), or a `rec` block or an exception may hold
    /// another.
    InFileTypeNameReused,
    /// A single-segment name whose in-file type definition lives in an
    /// ancestor namespace, which a namespace does not see unopened.
    InFileTypeOutsideNamespace,
    /// A single-segment name whose in-file type definition is followed by an
    /// `open` still in scope, which may bring a same-named type FCS binds
    /// instead.
    InFileTypeOpenedOver,
    /// A single-segment type name the innermost container declaring it
    /// declares only at other arities, where FCS binds one of the written
    /// arity further out: `List<int>` beside an in-file `List` names an
    /// opened generic, and a bare `Action` beside an in-file `Action<'T>`
    /// names an assembly `Action` in scope.
    InFileArityMismatch,
    /// A single-segment name inside an active `rec` block, where a
    /// forward-declared project type may not be in `type_defs` yet.
    RecursiveModuleActive,
    /// A dotted path whose head names a module declared anywhere in the
    /// enclosing `rec` block — it may descend into a forward-declared nested
    /// module.
    RecursiveModuleHead,
    /// An opaque / unmodelled `open` is in scope and could supply a shadowing
    /// type we do not model.
    OpaqueOpen,
    /// The path descends into a project **nested** module, whose own type of
    /// that name would win and which we do not enumerate.
    DescendsIntoNestedModule,
    /// A **dropped TypeDef** somewhere the walk would look could be the type
    /// FCS binds (a path-scoped, pre-walk gate rather than a per-tier veto).
    DroppedTypeCouldRoot,
    /// A manifest auto-open surface is uncertain *name-blind*: the projection is
    /// incomplete across a whole namespace, so no tier is safe to prefer.
    ManifestSurfaceUncertain,
    /// A manifest auto-open surface declares the head at the written position,
    /// and no reading out-ranking that surface resolved the path.
    ManifestSurfaceContest,
    /// A manifest auto-open surface holds the head only at a *different* arity.
    /// FCS's arity preference is a fallback rather than a filter, so with no
    /// trustworthy exact-arity leaf the surface's generic may be what it binds.
    ManifestSurfaceArityFallback,
    /// The winning reading's leaf is an **authoritative** module, which can
    /// never be a type — FCS errors on the annotation and reports no use.
    AuthoritativeModuleLeaf,
    /// No reading matched at the written arity, but the name has an occupant at
    /// another one, which FCS binds (with an arity error) rather than treating
    /// the name as absent.
    WrongArityOccupant,
    /// An in-scope assembly `[<AutoOpen>]` module declares a nested type or
    /// module of exactly the head's name.
    AssemblyAutoOpenShadow,
    /// A project `[<AutoOpen>]` module in the reading could own the written
    /// path, and sema does not enumerate its types.
    ProjectAutoOpenShadow,
    /// The reading's namespace belongs to an assembly whose type abbreviations
    /// could not be decoded, so what it declares there is unknowable.
    UnknowableAbbreviationShadow,
    /// A project entity — a value with member access on it, an exact project
    /// module path, or a lexically-in-scope nested module — binds this
    /// **value** path, so F# resolves it in-project and the assembly index must
    /// not be consulted.
    ///
    /// The bucket that sizes the value walk's missing *per-member merge* model:
    /// a project module and an assembly namespace of one name merge member by
    /// member in FCS, and until that is modelled the whole path declines here.
    ProjectPathShadow,
    /// A project **type or module** of this name binds a *type* path. The
    /// type-namespace sibling of [`Self::ProjectPathShadow`], and a strictly
    /// narrower question: a project *value* of the name does not shadow a type
    /// in type position, so the two walks ask different predicates and a census
    /// that merged them could not tell which model to fix.
    ProjectTypePathShadow,
    /// The reading lands on a type abbreviation whose target cannot be chased —
    /// structural, generic, unloaded, or ambiguous — so the path can neither
    /// resolve through it nor confidently fall past it. One cause for both
    /// walks: chasing an alias is the same question in either, with the same
    /// fix.
    AliasTargetUnchaseable,
    /// The reading roots at an alias with a `ModuleSuffix` **companion module**,
    /// whose members FCS routes `Alias.Member` to rather than the target's — a
    /// module-over-target precedence sema does not model.
    AliasCompanionModule,
    /// The path roots (or descends) through a *chased* alias and a later
    /// segment is absent from the target's modelled surface. FCS owns such a
    /// reading, and the tail may live on a surface the walk does not enumerate
    /// (a union case, an augmentation, a dropped member), so absence does not
    /// prove absence: the reading keeps the path rather than ceding it.
    AliasOwnedTail,
    /// A `Type.Case` **pattern head** is bound by something that is not a union
    /// declaring the case — a class, an abbreviation, a caseless union, or two
    /// unions owning it at different arities. F# would keep searching outward
    /// past some of these; telling "provably cannot supply this name" from
    /// "occupies it" needs a whole member surface we do not always have.
    CasePatternHeadOccupied,
    /// The current module's own name qualifies the path, which FCS does not
    /// bind as a self-qualifier.
    SelfModuleShadowed,
    /// The reading lands on a type-abbreviation marker, which we never resolve
    /// through.
    AbbreviationOpaque,
    /// Several references contest the rooting of this path and none is
    /// authoritative.
    ContestedRooting,
    /// A type binding evicted the value of this name from scope, so the
    /// assembly tiers are unsafe for it.
    ValueEvicted,
    /// An `unmodelled_open_active` open is in scope and a higher-priority
    /// reading differs from — or shadows — the as-written root, so the root
    /// binding is unsafe.
    UnmodelledOpenRoot,
    /// A **qualified** (or `global.`-rooted) attribute path, which the
    /// attribute resolver declines wholesale rather than making every
    /// qualifier segment participate in every shadow guard.
    QualifiedAttribute,
    /// An attribute candidate resolving to an in-file type the resolver cannot
    /// trust here: the name is also a generic/exception/auto-open type, sits in
    /// a `rec` block, or an `open` later than the definition could redirect it.
    AttributeInFileUnreliable,
    /// A project type of this name — declared later in the file, in a sibling
    /// block, or in a preceding Compile-order file — could satisfy the path
    /// invisibly, so neither its match nor its no-match is trustworthy.
    ProjectTypeShadow,
    /// An attribute candidate whose `…Attribute`-suffix contest the resolver
    /// cannot rule on.
    AttributeUnrulable,
    /// An attribute candidate whose leaf is a module or an abbreviation marker:
    /// FCS chases neither in attribute position the way the walk would, and the
    /// interaction is unprobed.
    AttributeOpaqueLeaf,
    /// A dotted **value** path whose head is opaque before the assembly walk is
    /// reached: an opaque value/dotted open could supply it, the head was
    /// staled by a later `open`'s generation barrier, or its unqualified slot
    /// is in an unorderable contest with a type. Distinct from
    /// [`Self::OpaqueOpen`], which is the type path's pre-walk twin.
    OpaqueValueHead,
    /// A definite-value head whose FCS unqualified slot is in an *unorderable*
    /// contest with a type of the same name, so the path may be read as
    /// module/type-qualified rather than as member access.
    HeadSlotUnordered,
    /// A qualifier naming a type an earlier `namespace global` block of the
    /// file declared: FCS adds it when that block ends, in an order against
    /// the current block's implicit open that the walk does not record.
    EarlierBlockRootType,
    /// A type qualifying a member or case with no type arguments written
    /// (`T.M`, `T.Case`), where a namesake of lower generic arity may be in
    /// scope: FCS tries same-named types fewest-generic-parameters first, so
    /// the latest declaration of the name need not be the one it binds (#323).
    QualifierArityNamesake,
    /// A same-file type qualifying a member or case in an expression
    /// (`T.M`, `T.Case`) where an earlier file's namespace or module named
    /// `T`, at a completion the head reaches, exports a type named `M`: FCS
    /// asks every module or namespace of the head's name for the rest of the
    /// path before any type, so `T.M` names that type (its constructor), for
    /// which sema has no target (#1415).
    HeadContainerHoldsResidual,
    /// A type-qualified case (`U.Case`) whose union type may carry an
    /// error-level attribute (`CaseAttributes::on_type`): FCS checks each
    /// type on a qualified path while resolving it, and such an attribute
    /// leaves the path unresolved.
    CaseTypeAttributed,
    /// A name declared under a module that may carry an error-level
    /// attribute, used from outside it, or a referenced-assembly entity that
    /// carries one or sits in one that does
    /// (`Resolver::behind_attributed_entity`):
    /// FCS checks every entity a qualified path names on its way to the item
    /// (`SendEntityPathToSink`), and the module an `open` names, and such an
    /// attribute leaves the path unresolved or abandons the `open`.
    EntityAttributed,
    /// A dotted path whose head is a constructor **case**: a nullary case has
    /// no dottable members, so FCS reads it as a qualifier into a same-named
    /// module or type we could not resolve.
    CaseQualifierHead,
    /// A dotted path headed by the raw `global` namespace-root marker, which is
    /// not a name use.
    GlobalMarkerHead,
    /// A reading of this path may be **signature-exposed**, and FCS binds the
    /// signature — so no lower-priority candidate may be committed.
    SignatureScreened,
    /// A **same-file** type owns this exact case, rooting the reference in this
    /// file, so an earlier file's same-written-path case is never the target.
    SameFileCaseShadow,
    /// An explicit `open` puts a referenced-assembly entity of a `Type.Case`
    /// pattern head's name in scope, above the project case reading that would
    /// otherwise bind — so the project reading may not be committed and the
    /// assembly one is an entity we decline to resolve through.
    AssemblyCaseHeadContends,
    /// The env's projection is incomplete — some DLL is present that could not
    /// be read at all — so every assembly-rooted reading in the file was
    /// withdrawn (`Resolution::sealed_under_incomplete_projection`), and so was
    /// every use of a declaration of the file that an `open` in scope follows
    /// (`Resolver::withheld`): the missing DLL may declare a namesake the
    /// `open` brings in.
    IncompleteAssemblies,
    /// A **bare** name's latest in-scope entry was staled by a later `open`'s
    /// generation barrier: that open brings names we cannot list, any of which
    /// may shadow this one, so the name defers. The bare-name twin of the
    /// staled head [`Self::OpaqueValueHead`] names for a dotted path.
    OpenBarrierStaled,
    /// An `open` brought the name in as an **assembly union case or
    /// active-pattern tag**, for which the fold names no target: no member
    /// exists to point at, so the entry is in scope, shadows by position, and
    /// commits nothing.
    AssemblyCaseUntargeted,
    /// An `open` brought the name in as a **type name** taking FCS's
    /// unqualified constructor slot. The slot's shadowing is modelled; the
    /// construction it names is not.
    OpenedTypeName,
    /// An `open` brought the name in as an **overload set** or a
    /// metadata-ambiguous static — choosing among them is the type checker's
    /// job, not name resolution's.
    OpenedOverloadSet,
    /// An opened **exception constructor** whose bare slot a same-surface value
    /// or type may take — an eviction the bare-name lookup does not model.
    OpenedExceptionShadowed,
    /// The `open`'s fold group carries names it **cannot list** (a dropped
    /// type, an unenumerable surface, a nested module behind a project
    /// `[<AutoOpen>]`), so the fold order — and with it which entry FCS binds —
    /// is not decidable, and every name the group brings in defers.
    OpenFoldResidue,
    /// **More than one surface** an `open` folds supplies the name, and which
    /// one FCS binds depends on an order sema does not model (assembly
    /// reference order, or a straddle across auto-open fragments).
    OpenFoldCollision,
    /// An assembly surface F# opens with **no source `open`** — an implicitly
    /// opened namespace (`Some` and `None` in `Microsoft.FSharp.Core`), a
    /// retained manifest `[<AutoOpen>]` module, the root namespace — supplies a
    /// value of this bare name, and sema folds no scope entry for it, so the
    /// name finds nothing to commit.
    ImplicitSurfaceUnfolded,
    /// A contributor the walk does not model — an `[<AutoOpen>]` module or type
    /// folding back into its enclosing scope, an earlier file's root-level
    /// one, a `rec` block's later binder, a constructible type, an `extern`, a
    /// static the projection drops — may have put this name in the
    /// environment after the entry the walk would commit
    /// (`docs/unmodelled-contributors.md`).
    UnmodelledContributor,
    /// A bare name inside a computation expression that a custom operation
    /// of its builder (`[<CustomOperation("name")>]`) may take: its type is
    /// known, and the operations it and every extension in scope may offer
    /// include the name.
    CustomOperationMayTake,
    /// A bare name inside a computation expression whose builder's custom
    /// operations the walk cannot list: its type is unknown, or some route
    /// that could add an operation is unread.
    CustomOperationsUnknown,
    /// A bare expression name found an **assembly union case** in scope, but a
    /// constructible type of the same name may hold FCS's unqualified
    /// constructor slot here and evict it
    /// (`Resolver::assembly_case_slot_contested`).
    AssemblyCaseSlotContested,
    /// An assembly union case shares its name with another entry of its own
    /// fold surface — a second case, a sibling type — or with a later literal
    /// there, in an order the fold cannot vouch for.
    AssemblyCaseUnordered,
    /// A binder the walk knows is in scope but does not intern may capture
    /// the name: a custom operation's variable (`join x in …`, `… into g`).
    /// See [`ResolvedFile::opaque_binders`].
    OpaqueBinder,
    /// A single-segment name an earlier file declares a type of, where the
    /// project declares another type of the name (any path, any arity, this
    /// file included) or one it could not place, so an `[<AutoOpen>]` module
    /// or another arity may be what FCS binds.
    EarlierTypeNameReused,
    /// A single-segment name an earlier file declares a type of, where an
    /// explicit `open` may supply the name through a shadow the walk cannot
    /// rule out.
    EarlierTypeOpenedOver,
    /// A single-segment name an earlier file's type declares in the enclosing
    /// namespace, where a referenced assembly may contribute to that
    /// namespace (a same-named type, an `[<AutoOpen>]` module), or the
    /// assemblies' identities are incomplete.
    EarlierTypeNamespaceShared,
    /// A single-segment name an earlier file declares a type of, but not
    /// directly in the enclosing namespace (or there is none): an
    /// `[<AutoOpen>]` module may bring it into scope ahead of every implicit
    /// open and the root, and which one FCS binds is not modelled.
    EarlierTypeOutsideNamespace,
    /// The name reached a union case whose representation is `private`
    /// (`type U = private X | Y`) from outside the union's container. The type
    /// is accessible, so an `open` still brings the case in and `U.X` still
    /// finds it, and FCS rejects the use (FS1093); a module-qualified `M.X`
    /// skips the case and looks on. Either way there is no case to commit
    /// (`Resolver::case_usable_here`).
    CaseRepresentationInaccessible,
    /// A module- or namespace-qualified member the container declares more
    /// than once — two unions sharing a case name, a value beside a case, an
    /// exception beside a case — where FCS's order for the route (expression,
    /// pattern, namespace fragments) picks a declaration the walk does not
    /// model.
    QualifiedNameDeclaredTwice,
}

impl DeclineCause {
    /// Every variant, for a census that must emit a count per cause **including
    /// the zeros**. A consumer that collected only the causes it observed would
    /// mint a different metric set each run, which is the sparse-map failure
    /// `docs/continuous-measurements.md` names; iterating this cannot.
    pub const ALL: &'static [DeclineCause] = &[
        DeclineCause::SameFileAutoOpenType,
        DeclineCause::InFileTypeNameReused,
        DeclineCause::InFileTypeOutsideNamespace,
        DeclineCause::InFileArityMismatch,
        DeclineCause::InFileTypeOpenedOver,
        DeclineCause::RecursiveModuleActive,
        DeclineCause::RecursiveModuleHead,
        DeclineCause::OpaqueOpen,
        DeclineCause::DescendsIntoNestedModule,
        DeclineCause::DroppedTypeCouldRoot,
        DeclineCause::ManifestSurfaceUncertain,
        DeclineCause::ManifestSurfaceContest,
        DeclineCause::ManifestSurfaceArityFallback,
        DeclineCause::AuthoritativeModuleLeaf,
        DeclineCause::WrongArityOccupant,
        DeclineCause::AssemblyAutoOpenShadow,
        DeclineCause::ProjectAutoOpenShadow,
        DeclineCause::UnknowableAbbreviationShadow,
        DeclineCause::ProjectPathShadow,
        DeclineCause::ProjectTypePathShadow,
        DeclineCause::AliasTargetUnchaseable,
        DeclineCause::AliasCompanionModule,
        DeclineCause::AliasOwnedTail,
        DeclineCause::CasePatternHeadOccupied,
        DeclineCause::SelfModuleShadowed,
        DeclineCause::AbbreviationOpaque,
        DeclineCause::ContestedRooting,
        DeclineCause::ValueEvicted,
        DeclineCause::UnmodelledOpenRoot,
        DeclineCause::QualifiedAttribute,
        DeclineCause::AttributeInFileUnreliable,
        DeclineCause::ProjectTypeShadow,
        DeclineCause::AttributeUnrulable,
        DeclineCause::AttributeOpaqueLeaf,
        DeclineCause::OpaqueValueHead,
        DeclineCause::HeadSlotUnordered,
        DeclineCause::EarlierBlockRootType,
        DeclineCause::QualifierArityNamesake,
        DeclineCause::HeadContainerHoldsResidual,
        DeclineCause::CaseTypeAttributed,
        DeclineCause::EntityAttributed,
        DeclineCause::CaseQualifierHead,
        DeclineCause::GlobalMarkerHead,
        DeclineCause::SignatureScreened,
        DeclineCause::SameFileCaseShadow,
        DeclineCause::AssemblyCaseHeadContends,
        DeclineCause::IncompleteAssemblies,
        DeclineCause::OpenBarrierStaled,
        DeclineCause::AssemblyCaseUntargeted,
        DeclineCause::OpenedTypeName,
        DeclineCause::OpenedOverloadSet,
        DeclineCause::OpenedExceptionShadowed,
        DeclineCause::OpenFoldResidue,
        DeclineCause::OpenFoldCollision,
        DeclineCause::ImplicitSurfaceUnfolded,
        DeclineCause::UnmodelledContributor,
        DeclineCause::CustomOperationMayTake,
        DeclineCause::CustomOperationsUnknown,
        DeclineCause::AssemblyCaseSlotContested,
        DeclineCause::AssemblyCaseUnordered,
        DeclineCause::OpaqueBinder,
        DeclineCause::EarlierTypeNameReused,
        DeclineCause::EarlierTypeOpenedOver,
        DeclineCause::EarlierTypeNamespaceShared,
        DeclineCause::EarlierTypeOutsideNamespace,
        DeclineCause::CaseRepresentationInaccessible,
        DeclineCause::QualifiedNameDeclaredTwice,
    ];

    /// A stable snake-case label, for a census key that must mean the same
    /// thing in every run of a series.
    pub fn label(self) -> &'static str {
        match self {
            DeclineCause::SameFileAutoOpenType => "same_file_auto_open_type",
            DeclineCause::InFileTypeNameReused => "in_file_type_name_reused",
            DeclineCause::InFileTypeOutsideNamespace => "in_file_type_outside_namespace",
            DeclineCause::InFileArityMismatch => "in_file_arity_mismatch",
            DeclineCause::InFileTypeOpenedOver => "in_file_type_opened_over",
            DeclineCause::RecursiveModuleActive => "recursive_module_active",
            DeclineCause::RecursiveModuleHead => "recursive_module_head",
            DeclineCause::OpaqueOpen => "opaque_open",
            DeclineCause::DescendsIntoNestedModule => "descends_into_nested_module",
            DeclineCause::DroppedTypeCouldRoot => "dropped_type_could_root",
            DeclineCause::ManifestSurfaceUncertain => "manifest_surface_uncertain",
            DeclineCause::ManifestSurfaceContest => "manifest_surface_contest",
            DeclineCause::ManifestSurfaceArityFallback => "manifest_surface_arity_fallback",
            DeclineCause::AuthoritativeModuleLeaf => "authoritative_module_leaf",
            DeclineCause::WrongArityOccupant => "wrong_arity_occupant",
            DeclineCause::AssemblyAutoOpenShadow => "assembly_auto_open_shadow",
            DeclineCause::ProjectAutoOpenShadow => "project_auto_open_shadow",
            DeclineCause::UnknowableAbbreviationShadow => "unknowable_abbreviation_shadow",
            DeclineCause::ProjectPathShadow => "project_path_shadow",
            DeclineCause::ProjectTypePathShadow => "project_type_path_shadow",
            DeclineCause::AliasTargetUnchaseable => "alias_target_unchaseable",
            DeclineCause::AliasCompanionModule => "alias_companion_module",
            DeclineCause::AliasOwnedTail => "alias_owned_tail",
            DeclineCause::CasePatternHeadOccupied => "case_pattern_head_occupied",
            DeclineCause::SelfModuleShadowed => "self_module_shadowed",
            DeclineCause::AbbreviationOpaque => "abbreviation_opaque",
            DeclineCause::ContestedRooting => "contested_rooting",
            DeclineCause::ValueEvicted => "value_evicted",
            DeclineCause::UnmodelledOpenRoot => "unmodelled_open_root",
            DeclineCause::QualifiedAttribute => "qualified_attribute",
            DeclineCause::AttributeInFileUnreliable => "attribute_in_file_unreliable",
            DeclineCause::ProjectTypeShadow => "project_type_shadow",
            DeclineCause::AttributeUnrulable => "attribute_unrulable",
            DeclineCause::AttributeOpaqueLeaf => "attribute_opaque_leaf",
            DeclineCause::OpaqueValueHead => "opaque_value_head",
            DeclineCause::HeadSlotUnordered => "head_slot_unordered",
            DeclineCause::EarlierBlockRootType => "earlier_block_root_type",
            DeclineCause::QualifierArityNamesake => "qualifier_arity_namesake",
            DeclineCause::HeadContainerHoldsResidual => "head_container_holds_residual",
            DeclineCause::CaseTypeAttributed => "case_type_attributed",
            DeclineCause::EntityAttributed => "entity_attributed",
            DeclineCause::CaseQualifierHead => "case_qualifier_head",
            DeclineCause::GlobalMarkerHead => "global_marker_head",
            DeclineCause::SignatureScreened => "signature_screened",
            DeclineCause::SameFileCaseShadow => "same_file_case_shadow",
            DeclineCause::AssemblyCaseHeadContends => "assembly_case_head_contends",
            DeclineCause::IncompleteAssemblies => "incomplete_assemblies",
            DeclineCause::OpenBarrierStaled => "open_barrier_staled",
            DeclineCause::AssemblyCaseUntargeted => "assembly_case_untargeted",
            DeclineCause::OpenedTypeName => "opened_type_name",
            DeclineCause::OpenedOverloadSet => "opened_overload_set",
            DeclineCause::OpenedExceptionShadowed => "opened_exception_shadowed",
            DeclineCause::OpenFoldResidue => "open_fold_residue",
            DeclineCause::OpenFoldCollision => "open_fold_collision",
            DeclineCause::ImplicitSurfaceUnfolded => "implicit_surface_unfolded",
            DeclineCause::UnmodelledContributor => "unmodelled_contributor",
            DeclineCause::CustomOperationMayTake => "custom_operation_may_take",
            DeclineCause::CustomOperationsUnknown => "custom_operations_unknown",
            DeclineCause::AssemblyCaseSlotContested => "assembly_case_slot_contested",
            DeclineCause::AssemblyCaseUnordered => "assembly_case_unordered",
            DeclineCause::OpaqueBinder => "opaque_binder",
            DeclineCause::EarlierTypeNameReused => "earlier_type_name_reused",
            DeclineCause::EarlierTypeOpenedOver => "earlier_type_opened_over",
            DeclineCause::EarlierTypeNamespaceShared => "earlier_type_namespace_shared",
            DeclineCause::EarlierTypeOutsideNamespace => "earlier_type_outside_namespace",
            DeclineCause::CaseRepresentationInaccessible => "case_representation_inaccessible",
            DeclineCause::QualifiedNameDeclaredTwice => "qualified_name_declared_twice",
        }
    }
}

/// **Which kind of name contributor** a decline spoke from — the kind of the
/// reading being considered when the guard spoke, in the order the walk over
/// the resolver's list of name contributors meets them — or, for the two
/// ends, that no single contributor was in play.
///
/// A cause without its contributor cannot say what a change to the order
/// would do to it, which is the whole question a reorder asks. The ordering
/// is the walk's own: [`Self::PreWalk`] guards run before any reading is
/// tried, then explicit source `open`s, the implicit ones (`FSharp.Core`'s
/// seed and namespace-shaped manifest auto-opens), the enclosing namespace,
/// and finally the root / as-written reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContributorKind {
    /// The guard runs before the precedence walk starts, so no reading is in
    /// play and no reordering of the ladder can move it.
    PreWalk,
    /// A reading through an **explicit source `open`**.
    ExplicitOpen,
    /// A reading through an **implicit** open — `FSharp.Core`'s seed, or a
    /// namespace-shaped `[<assembly: AutoOpen>]`.
    ImplicitOpen,
    /// A reading through the **current enclosing namespace**.
    EnclosingNamespace,
    /// The **root / as-written** reading (the empty prefix).
    Root,
    /// The walk ran to completion and every tier declined, so no single tier
    /// owns the decline.
    WholeWalk,
}

impl ContributorKind {
    /// Every variant — see [`DeclineCause::ALL`] for why a census needs this
    /// rather than the tiers it happened to observe.
    pub const ALL: &'static [ContributorKind] = &[
        ContributorKind::PreWalk,
        ContributorKind::ExplicitOpen,
        ContributorKind::ImplicitOpen,
        ContributorKind::EnclosingNamespace,
        ContributorKind::Root,
        ContributorKind::WholeWalk,
    ];

    /// A stable snake-case label, for a census key that must mean the same
    /// thing in every run of a series.
    pub fn label(self) -> &'static str {
        match self {
            ContributorKind::PreWalk => "pre_walk",
            ContributorKind::ExplicitOpen => "explicit_open",
            ContributorKind::ImplicitOpen => "implicit_open",
            ContributorKind::EnclosingNamespace => "enclosing_namespace",
            ContributorKind::Root => "root",
            ContributorKind::WholeWalk => "whole_walk",
        }
    }
}

/// One recorded decline: the guard that declined, and the ladder position it
/// spoke from. See [`ResolvedFile::decline_site`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeclineSite {
    /// Which guard declined.
    pub cause: DeclineCause,
    /// Where in the precedence ladder it spoke from.
    pub tier: ContributorKind,
}

impl DeclineSite {
    /// A decline from a guard that runs before the precedence walk, so no
    /// reading is in play.
    pub(super) const fn pre_walk(cause: DeclineCause) -> DeclineSite {
        DeclineSite {
            cause,
            tier: ContributorKind::PreWalk,
        }
    }
}

/// The ways an `open` declaration **perturbs later name resolution** — the "why
/// a later name deferred" fact the [`ResolutionTrace`] exposes. Named for its
/// main constituents, the opacity flags, but it also carries the generation
/// barrier (see [`staled_earlier`](Self::staled_earlier)).
///
/// Each of the first three is a walk-state boolean the use-site resolvers
/// consult (see the field docs on the private `Resolver`); the fourth is the
/// `open_generation` bump. An open that triggers none is fully modelled — it
/// perturbs nothing. One that triggers any defers a category of later names
/// while it is in scope:
///
/// - [`opaque_value`](Self::opaque_value) — bare-name lookup skips every
///   *opened* entry (the open could shadow a modelled name with an
///   unenumerable value);
/// - [`opaque_dotted`](Self::opaque_dotted) — dotted-path *heads* defer (the
///   open's submodules / nested types are unmodelled, so a head through it
///   could be project- or assembly-rooted);
/// - [`unmodelled`](Self::unmodelled) — *qualified* paths defer (an `open
///   type`, or a plain `open` of an assembly module / class, whose nested
///   types we cannot enumerate);
/// - [`staled_earlier`](Self::staled_earlier) — the open raised the
///   generation barrier, staling every earlier opened name *and local binding*,
///   so a later dotted head through a staled entry defers even when none of the
///   three flags is set;
/// - [`imported_deferred`](Self::imported_deferred) — the open imported a name
///   that is *itself* `Deferred` (a cross-assembly duplicate, say), so a use of
///   that name defers with the open as its source — even though the open
///   modeled its import fully (no flag, no barrier).
/// - [`added_reading`](Self::added_reading) — the open contributed a namespace
///   **reading** / shortening prefix, a new qualified-path precedence entry.
///   Unlike the five above this is not a deferral mechanism in itself — a
///   reading usually *resolves* a name — but it re-orders qualified-path
///   precedence: a later dotted head can root at *this* reading in preference to
///   a lower open's, and if this reading owns the path with an *uncertain*
///   member (`open Low; open High; M.Mangled`, where `High.M.Mangled` is
///   undecidable) the head defers where deleting this open would let the lower
///   reading resolve. It fires far more broadly than the deferral flags (nearly
///   every meaningful namespace/module open adds a reading), so it marks the open
///   a *candidate* whose precedence a reader must correlate against the token —
///   never a proven cause. This is the reason `perturbs_resolution` means
///   "candidate", not "culprit".
///
/// **Attribution is by transition.** The three flags are monotone within a
/// top-level block (set true, never cleared until the block ends), so this
/// records the ones this open *flipped false→true* — a later open that would
/// independently set an already-set flag records `false` for it (the category
/// was already poisoned), so unblocking a name can need more than one deletion.
/// The generation is *not* monotone-saturating (it bumps on every barrier), so
/// `staled_earlier` fires for each open that raises one.
///
/// **Scope of the claim.** These are the *per-open* deferral mechanisms the
/// trace models — each is a property of the open itself. It does *not* enumerate
/// every deferral cause, and in particular cannot model the **per-token** ones,
/// which depend on the *use site*, not on any one open: an attribute whose
/// in-file type precedes a later open (every open advances the open frontier —
/// `latest_open_pos`), a member/qualified tail pending inference, or
/// pattern-position case suppression (`pattern_suppressed_case_ids`). So an open
/// with every field `false` is not *proof* it perturbs nothing — only that it
/// triggered none of the modeled per-open mechanisms; a caller must not label it
/// harmless.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct OpenOpacity {
    /// Set `opaque_value_open` — bare-name resolution skips opened entries.
    pub opaque_value: bool,
    /// Set `dotted_opacity` — dotted-path heads defer.
    pub opaque_dotted: bool,
    /// Set `unmodelled_open_active` — qualified paths defer.
    pub unmodelled: bool,
    /// Raised the `open_generation` barrier — stales earlier opened names and
    /// local bindings, so a later dotted head through one defers. Fires even
    /// when the three flags stay `false` (a childless assembly module that also
    /// names a namespace with a constructible type is one such open).
    pub staled_earlier: bool,
    /// Imported a name whose resolution is itself `Deferred` — a scope entry the
    /// open pushed that resolves to nothing definite (a cross-assembly duplicate
    /// resolved ambiguously). The open is the *source* of that deferred name,
    /// though it set no flag and raised no barrier.
    pub imported_deferred: bool,
    /// Contributed a namespace **reading** / shortening prefix — a new
    /// qualified-path precedence entry (`self.imports` and/or
    /// `self.open_shortening_prefixes` grew). Not a deferral mechanism itself:
    /// a reading usually *resolves* names. But it re-orders qualified-path
    /// precedence, so a later dotted head can root at this reading over a lower
    /// open's, deferring when this reading owns the path with an uncertain
    /// member. Fires for nearly every meaningful namespace/module open — a
    /// *candidate* marker, not a proven cause.
    pub added_reading: bool,
}

impl OpenOpacity {
    /// Whether this open perturbs later resolution through any modeled per-open
    /// mechanism — an opacity flag, the generation barrier, importing a deferred
    /// name, or adding a namespace-reading precedence entry. The candidate-culprit
    /// predicate; `false` means "triggered none of the modeled mechanisms", not
    /// "provably harmless" (see the type docs' scope note). Because
    /// `added_reading` fires for nearly every meaningful namespace/module open,
    /// `true` is decisively a *candidate*, not a culprit.
    pub fn perturbs_resolution(self) -> bool {
        self.opaque_value
            || self.opaque_dotted
            || self.unmodelled
            || self.staled_earlier
            || self.imported_deferred
            || self.added_reading
    }
}

/// One `open` declaration's contribution to a file's resolution-perturbing
/// state — the unit of the resolution-explain [`ResolutionTrace`]. Purely
/// diagnostic: it carries no resolution the walk consumes, only enough to point
/// a human at an `open` that could defer a name and say how it perturbs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenTrace {
    /// Source range of the whole `open …` declaration.
    pub range: TextRange,
    /// The opened path, `idText`-normalised (`["TypeEquality"]`; the type's
    /// path for an `open type`), past a leading `global` marker, which is not
    /// a segment (an escaped ``` ``global`` ``` is). Empty for a bare
    /// `global`, an `open type` target that is not a plain long identifier,
    /// or an unparsed target.
    pub path: Vec<String>,
    /// Whether this is an `open type …` (vs a plain `open <path>`).
    pub is_type: bool,
    /// Whether this is the **implicit** open of a block's own enclosing
    /// namespace, which every `namespace N` block performs before its first
    /// declaration (FCS's `ImplicitlyOpenOwnNamespace`). Its
    /// [`range`](Self::range) is then the header's namespace path. It folds
    /// every earlier fragment of `N` — the project's own files included — so
    /// a fragment the fold cannot enumerate perturbs every name in the block
    /// with no `open` written anywhere.
    pub implicit: bool,
    /// How this open perturbs later resolution (see [`OpenOpacity`]).
    pub opacity: OpenOpacity,
}

/// The **resolution-explain trace** for one file: every `open` declaration in
/// source order, each with how it perturbs later resolution ([`OpenTrace`]).
///
/// It answers "why did this name defer?" — the investigation `open
/// TypeEquality` poisoning a bare `List.replicate` motivated. Correlate a
/// token's [`Resolution`](ResolvedFile::resolution_at) (a
/// `Deferred(QualifiedAccess)`, say) with the perturbing opens
/// ([`OpenOpacity::perturbs_resolution`]); which one — if any — actually gated
/// this token is left to the reader, since the trace carries neither the head/
/// tail distinction nor per-token block scope.
///
/// Always computed (opens per file are few); read through
/// [`ResolvedFile::resolution_trace`]. Deterministic from source — two parses
/// of the same text trace identically — so it does not perturb the
/// `incremental ≡ batch` fold differential.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolutionTrace {
    /// Every `open` in the file, in source order (all top-level blocks and
    /// nested modules; correlate to a token by comparing [`OpenTrace::range`]).
    pub opens: Vec<OpenTrace>,
}

/// The **constructor-case kind** of an [`ExportedItem`] — which flavour of
/// constructor case it is (all of them also live in the constructor/pattern
/// namespace). `None` on an item's `case` field is an ordinary `let` value.
/// Each variant is set by exactly one producer call site, which already knows
/// the kind (`docs/export-decl-model-plan.md` Stage 1):
///
/// - [`Union`](Self::Union) — a union case; `require_qualified` is `true` for a
///   `[<RequireQualifiedAccess>]` union (reachable only as `Type.Case`), `false`
///   for a plain union case (also bare-/`Mod.Case`-reachable);
/// - [`Enum`](Self::Enum) — an `enum` case (always require-qualified);
/// - [`Exception`](Self::Exception) — an `exception E of …` constructor.
///
/// Stage 1 stores the kind but does not yet read it (the boolean
/// `ExportedItem::is_case` still drives every cross-file index); the
/// kind-sensitive commits it unlocks land in Stage 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseKind {
    /// A union case. `require_qualified` mirrors the union's
    /// `[<RequireQualifiedAccess>]` attribute — `true` when the case is reachable
    /// only as `Type.Case`, `false` for a plain (also bare-reachable) union case.
    Union { require_qualified: bool },
    /// An `enum` case (`type Color = Red = 0 | …`), always require-qualified.
    Enum,
    /// An `exception E of …` constructor.
    Exception,
}

/// Where an [`ExportedItem`]'s defining binder lives. Almost always the
/// declaring file's own arena ([`Self::Own`]); the one exception is a
/// signature-derived export (`docs/fsi-signature-restriction-plan.md`
/// Stage 2), whose [`ItemId`] range, provenance, and Compile slot belong to
/// the paired **implementation** while its def — the go-to-definition target
/// — is an ident in the **`.fsi`** ([`Self::Sig`]). [`ResolvedProject::item_def`]
/// follows the redirect; the same-file readers ([`ResolvedFile::resolved_def`]
/// et al.) treat a redirected def as cross-file and decline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportDef {
    /// A binder in the declaring file's own arena.
    Own(DefId),
    /// The paired signature's ident: `file` is the `.fsi`'s Compile-order
    /// index, `def` a binder in that slot's arena.
    Sig { file: usize, def: DefId },
}

/// A top-level binding a file contributes to files later in Compile order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedItem {
    /// The exported name, with backticks stripped (`idText` semantics).
    pub(super) name: ExportName,
    /// The module-qualified *path* (`["Shared", "foo"]`) a later file must use
    /// to reference this binding, or `None` when the binding sits in an
    /// anonymous (header-less) module and so has no qualified cross-file path we
    /// model. Only `Some` paths enter [`ProjectItems`]'s cross-file index.
    /// When `Some`, it is the export's declaration path, and its last name is
    /// [`Self::name`].
    pub(super) qualified: Option<DeclPath>,
    /// This binding's project-global handle.
    pub(super) id: ItemId,
    /// The defining binder — this file's arena, or the paired signature's
    /// (see [`ExportDef`]).
    pub(super) def: ExportDef,
    /// The **constructor-case kind** of this export ([`CaseKind`]), or `None` for
    /// an ordinary `let` value. `Some(_)` marks the export as also live in the
    /// constructor (pattern) namespace — a union case, an `enum` case, or an
    /// `exception` constructor. The boolean projection [`Self::is_case`] is
    /// carried into [`ProjectItems::case_item_ids`] so a *later* file can tell
    /// whether an opened cross-file [`Resolution::Item`] is a case — needed in
    /// pattern position ([`Resolver::case_reference`](super::state::Resolver::case_reference)) and to keep a
    /// case/module name collision sound
    /// ([`Resolver::case_classification`](super::state::Resolver::case_classification)). The kind itself
    /// (RQA union vs enum vs exception) is the payload the cross-file
    /// constructor-namespace and active-pattern features consume
    /// (`docs/export-decl-model-plan.md`).
    pub(super) case: Option<CaseKind>,
    /// This export's **accessibility**, as a prefix length of [`Self::qualified`]:
    /// `None` = public (accessible everywhere); `Some(k)` = accessible only from a
    /// reference site within the `k`-segment prefix of the qualified path — the
    /// export's *access-root*. The access-root is F#'s `private` visibility scope,
    /// oracle-pinned and **inherited**:
    ///
    /// - own `let private X` at `[…C, X]` → `Some(C.len())` (its container `C`);
    /// - a value in `module private M` (M at `[…P, M]`) → `Some(P.len())` (M's
    ///   *parent* `P` — a `private` module is visible in its enclosing scope);
    /// - a union/`exception` case of a `private` type in `M` → `Some(M.len())`;
    /// - a public export → `None`.
    ///
    /// Stacked `private` boundaries take the **deepest** (longest prefix). Because
    /// the access-root is always a proper prefix (a container) of the path, a
    /// length suffices, and [`Resolver::open_module_values`](super::state::Resolver::open_module_values)
    /// / the collapse recovery filter through [`accessible_from`]. `internal` is
    /// intra-project-visible (one assembly), so only `private` narrows this.
    pub(super) access_root_len: Option<usize>,
    /// For a case of a union whose **representation** is `private` (`type U =
    /// private X | Y`), the union's container: a use outside it may not commit
    /// to the case ([`Resolver::case_usable_here`](super::state::Resolver::case_usable_here)).
    /// `None` for every other export.
    ///
    /// A dimension apart from [`Self::access_root_len`] because FCS treats it
    /// apart. An inaccessible *type* (or enclosing module) hides its cases: an
    /// `open` does not bring them in, so an earlier same-named name stays
    /// visible. An inaccessible *representation* leaves the type visible, so
    /// the `open` still brings the case in, shadowing that earlier name, and
    /// the use is FS1093 — the selection queries must keep seeing the case,
    /// and only the commit may not.
    pub(super) repr_access_root: Option<Vec<String>>,
    /// `true` when the defining module-level `let` binding carried **any
    /// attribute list** (on the binding or its enclosing `let` decl) — a
    /// maybe-`[<Literal>]`. A literal value is an FCS *constant pattern*, which
    /// contests the pattern namespace against constructor cases (latest-wins in
    /// `ePatItems`), and attribute identity cannot be verified from source (a
    /// shadowing `LiteralAttribute` alias is undetectable), so presence is the
    /// sound over-approximation: an attributed value makes a colliding bare case
    /// use **defer**, while an unattributed value provably cannot be a literal
    /// and never contests. Always `false` for cases and active-pattern case
    /// handles.
    pub(super) attributed: bool,
    /// For a union, enum or exception case, where an error-level attribute
    /// may sit ([`CaseAttributes`]). Nowhere for every other export.
    pub(super) case_attributes: CaseAttributes,
    /// Whether a module enclosing the declaration may carry an error-level
    /// attribute ([`attributes_may_be_error_level`](super::decls::attributes_may_be_error_level)).
    /// FCS checks every module a qualified path names
    /// (`SendEntityPathToSink`), and the module an `open` or a module
    /// abbreviation names; an error-level attribute leaves the path
    /// unresolved or abandons the declaration. A later file reaches the
    /// export through one or the other, so it may not commit to it
    /// ([`ProjectItems::attributed_module_item_ids`]).
    pub(super) under_attributed_module: bool,
}

/// Where a union case, an enum case or an exception may carry an
/// **error-level**
/// attribute: an `[<Obsolete(…, true)>]` or a `[<CompilerMessage(…,
/// IsError = true)>]` (`CheckFSharpAttributes`).
///
/// FCS checks a case's attributes and its union's, or an exception's, at
/// every use of it as a head, before the arguments (`ApplyUnionCaseOrExn`:
/// `CheckUnionCaseAttributes` / `CheckEntityAttributes` committed). An
/// error-level one raises there, which abandons the pattern under the head,
/// so nothing under it binds, and an expression's arguments go unchecked.
/// A union type on the path of a qualified head (`U.Case`) is checked
/// earlier still, while the path resolves (`SendEntityPathToSink`), so an
/// error-level attribute on the type leaves such a head unresolved.
///
/// Which attribute a name denotes is not read: every attribute whose
/// argument may be two or more arguments counts
/// ([`attributes_may_be_error_level`](super::decls::attributes_may_be_error_level)),
/// since both error-level forms take at least two.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CaseAttributes {
    /// The union or enum type, or the exception itself.
    pub(super) on_type: bool,
    /// Any case of the union: FCS checks the case it resolves to, which for
    /// a duplicated case name (FS0023) is its first declaration, not
    /// necessarily the one exported.
    pub(super) on_cases: bool,
}

impl CaseAttributes {
    /// Whether a pattern under a head resolving to the case may be
    /// abandoned.
    pub(super) fn may_abandon_pattern(self) -> bool {
        self.on_type || self.on_cases
    }
}

impl ExportedItem {
    /// The exported name (`idText`-normalised: surrounding double-backticks
    /// removed). `env` must be the env the export was resolved against.
    pub fn name<'e>(&self, env: &'e AssemblyEnv) -> &'e str {
        self.name.text(env.names())
    }

    /// The module-qualified cross-file path, if any (see the field docs).
    /// `env` must be the env the export was resolved against.
    pub fn qualified_path(&self, env: &AssemblyEnv) -> Option<Vec<String>> {
        self.qualified.as_ref().map(|path| path.spell(env.names()))
    }

    /// This binding's project-global [`ItemId`].
    pub fn id(&self) -> ItemId {
        self.id
    }

    /// The defining binder in the declaring file's **own** arena, or `None`
    /// for a signature-derived export whose def lives in the paired `.fsi`
    /// (reach it through [`ResolvedProject::item_def`], which follows the
    /// cross-file redirect).
    pub fn def(&self) -> Option<DefId> {
        match self.def {
            ExportDef::Own(d) => Some(d),
            ExportDef::Sig { .. } => None,
        }
    }

    /// Whether this export is a **constructor case** (a union / `enum` /
    /// `exception` constructor — see [`Self::case`]), i.e. also live in the
    /// constructor (pattern) namespace. The boolean the cross-file indices key
    /// on; a lossless projection of [`Self::case_kind`].
    pub(super) fn is_case(&self) -> bool {
        self.case.is_some()
    }

    /// The [`CaseKind`] this export carries, or `None` for an ordinary value
    /// (see the `case` field). Exposes the stored kind so it can be observed;
    /// there is no runtime consumer in Stage 1 of `docs/export-decl-model-plan.md`
    /// (the kind-sensitive commits land in Stage 3).
    pub fn case_kind(&self) -> Option<CaseKind> {
        self.case
    }
}

/// The top-level bindings a file exports, in source order.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExportedItems {
    pub(super) items: Vec<ExportedItem>,
}

impl ExportedItems {
    /// The exported items, in source order.
    pub fn iter(&self) -> impl Iterator<Item = &ExportedItem> + '_ {
        self.items.iter()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// A part of a file whose binders the walk knows of without walking: it resolves
/// no use there that such a binder could capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpaqueRegion {
    /// The whole file: a signature file. It covers binders only: the walk
    /// interns a signature's explicit type parameters and resolves their uses
    /// (the `signature_walk` module), and declines every other
    /// binder there, which captures no use it resolves.
    WholeFile,
    /// A range in which the walk resolves no name a binder there could
    /// capture: a member of a type augmentation or an exception, which it does
    /// not enter, or an attribute's argument. (An attribute's own name, a type
    /// use, is resolved wherever it is, except in a declaration FCS drops
    /// directly in a namespace, which the walk does not enter at all.)
    Range(TextRange),
}

/// A field of an in-file record that FCS's record-label table names for a
/// label on a receiver of unknown type
/// ([`ResolvedFile::field_label_on_unknown_receiver`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldLabel {
    /// The record's `type` binder.
    pub record: DefId,
    /// The record's number of type parameters.
    pub arity: usize,
    /// The range of the field's name in the record's declaration.
    pub field: TextRange,
}

/// A [`FieldLabel`] with the label it answers, which the extension gate
/// reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FieldLabelEntry {
    pub(super) name: String,
    pub(super) label: FieldLabel,
}

/// What later files may read of one file: everything the Compile-order
/// fold's per-file transition and the cross-file reads
/// ([`ResolvedProject::item_def`]) take, and nothing else (`docs/resolve-what-a-request-reads-plan.md`, D1). Its contents are
/// whatever those compile against: a field a later file reads belongs here,
/// and one only the file's own requests read belongs on [`ResolvedFile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSurface {
    /// The file's declaration defs
    /// ([`DefSpace::Declaration`]), which every
    /// export and placed type names.
    pub(super) defs: SpaceDefs,
    /// Every declaration the walk placed, by its kind: each type definition
    /// with a real path — its def, path, arity and access root — in walk
    /// order, for [`ProjectItems::earlier_types`].
    /// A later file names one by its position here
    /// ([`Resolution::EarlierFileDecl`]), as it names an export by its
    /// [`ItemId`]: an edit elsewhere in this file renumbers its defs but not
    /// this order, so a later file reused across the edit still names the
    /// same type.
    pub(super) placed_decls: Vec<PlacedDecl>,
    /// How many declarations of each name the file makes that the walk did
    /// not place (a headerless file's, an exception, an augmentation head, a
    /// signature's, one the walk never reached), so a later file can never
    /// mistake "declared here, unplaced" for "not declared".
    pub(super) unplaced_types: HashMap<String, usize>,
    /// The full paths and generic arities of those of
    /// [`Self::unplaced_types`] whose place is known — a signature's types
    /// and exceptions — by name; each name's remaining unplaced declarations
    /// are of unknown place and arity.
    pub(super) unplaced_type_places: TypePlaces,
    /// The file's syntactic whole-file module-simple-name pre-scan (see
    /// [`Resolver::own_module_simple_names`](super::state::Resolver)), carried
    /// into [`ProjectItems::project_module_simple_names`] by the Compile-order
    /// fold beside the file's type names ([`own_type_simple_names`]).
    pub(super) own_module_simple_names: HashSet<String>,
    /// What the file contributes to later files through routes the walk does
    /// not model ([`FileContributions`]), carried into
    /// [`ProjectItems`] by the Compile-order fold.
    pub(super) contributions: FileContributions,
    /// See [`Resolver::declares_core_attribute_alias`](super::state::Resolver),
    /// carried into [`ProjectItems::core_attribute_alias_declared`].
    pub(super) declares_core_attribute_alias: bool,
    /// The extension-member names this file's tree declares, read from its
    /// syntax and its attribute verdicts. [`Self::extension_names()`] adds
    /// what [`Self::damage`] may.
    pub(super) extension_names: ExtensionNames,
    pub(super) exports: ExportedItems,
    /// The project-global [`ItemId`] of this file's *first* export — the base
    /// of the contiguous range its items occupy. Zero for a single-file caller;
    /// set by the Compile-order fold otherwise. Lets [`ResolvedFile::resolved_def`] map
    /// an own-item handle back to a local export index.
    pub(super) item_base: u32,
    /// The file's cross-file declarations, in source order — the single currency
    /// [`ProjectItems::extend_with`] folds (`docs/export-decl-model-plan.md`
    /// Stage 2). Every cross-file index derives from this list.
    pub(super) export_decls: Vec<ExportDecl>,
    /// `Some` iff this is a `.fsi` **signature file**
    /// (`docs/fsi-signature-restriction-plan.md`): its screen. A signature
    /// slot owns no `ItemId` range and records no resolutions; its arena
    /// holds the exported idents' binders ([`Self::sig_exports`] points into
    /// it). `None` for every implementation file.
    pub(super) sig_screen: Option<Arc<SigScreen>>,
    /// The signature's exactly-modelled surviving surface (Stage 2), in
    /// signature source order — stashed here at the signature's slot and
    /// materialised **at the paired implementation's slot**
    /// ([`Self::append_signature_exports`]). Empty for implementation files
    /// and for signatures with no modelled surface. Part of the file's fold
    /// contribution ([`FileSurface::same_contribution`]): a `.fsi` edit that
    /// changes the surface must invalidate the incremental fold's suffix.
    pub(super) sig_exports: Vec<SigExport>,
    /// What the text [`ResolvedFile::recovery`] reports damaged may declare
    /// or open (`resolve::extension_names::damage`), or `None` for a clean
    /// file. Later files read the names it may declare
    /// ([`Self::extension_names()`]); whether it may open something is read
    /// only by the file's own gate ([`ResolvedFile::opens_unenumerated`]).
    /// Like the reading it is
    /// read under, resolution never consults it.
    pub(super) damage: Option<Damage>,
}

impl FileSurface {
    /// The declaration def `id` names, or `None` when `id` is a local def or
    /// past the end.
    pub(super) fn def(&self, id: DefId) -> Option<&Def> {
        self.defs.get(id)
    }

    /// The extension-member names this file may declare: what its tree
    /// declares (read off its syntax by `resolve::extension_names`), and, if
    /// the parser recovered from it, every name its damaged text spells
    /// (`resolve::extension_names::damage`).
    pub fn extension_names(&self) -> ExtensionNames {
        let mut names = self.extension_names.clone();
        if let Some(damage) = &self.damage {
            names.absorb(&damage.names);
        }
        names
    }

    /// Whether `self` and `other`, two resolutions of the file at one Compile
    /// slot, make the same [`FoldContribution`].
    ///
    /// The incremental fold ([`resolve_project_incremental`](super::resolve_project_incremental))
    /// asks this of a *recomputed* file; while it holds and the slot's inputs
    /// are unchanged, a later file whose tree is unchanged is reused.
    /// **Precondition:** both were resolved with the same entering item base,
    /// which the caller guarantees by comparing only while the prefix is in
    /// sync, so the [`ItemId`]s inside the exports are numbered from the same
    /// origin and directly comparable.
    ///
    /// The item count is checked before either value is built, so that a
    /// file whose count changed does not pay for deriving both export
    /// indices ([`FileExportIndices::derive`] can be quadratic in the file's
    /// declarations). The count is also a field of the value
    /// ([`FoldField::ItemCount`]), so this is still exactly "every
    /// [`FoldField`] that `comparison` compares agrees"
    /// ([`FoldContribution::agrees`]); the fold compares every one
    /// ([`FoldComparison::EveryField`]).
    pub(super) fn same_contribution(
        &self,
        other: &FileSurface,
        names: &NameTable,
        comparison: FoldComparison,
    ) -> bool {
        (self.exports.items.len() == other.exports.items.len()
            || !comparison.compares(FoldField::ItemCount))
            && self
                .fold_contribution(names)
                .agrees(&other.fold_contribution(names), comparison)
    }

    /// What the incremental fold compares of this file ([`FoldContribution`]).
    pub(super) fn fold_contribution(&self, names: &NameTable) -> FoldContribution<'_> {
        FoldContribution {
            direct: self.direct_contribution(),
            export_indices: FileExportIndices::from_decls(self, names),
            sig_exports: &self.sig_exports,
            extension_names: self.extension_names(),
        }
    }

    /// The part of this file's [`FoldContribution`] that
    /// [`ProjectItems::extend_with`] folds as it is ([`DirectContribution`]).
    ///
    /// Every field of the surface is named here, so a new one is a compile
    /// error until it is either compared or set aside with its reason.
    pub(super) fn direct_contribution(&self) -> DirectContribution<'_> {
        let FileSurface {
            // The fold's transition does not read it: a later file names an
            // earlier declaration by its `ItemId` or by its position among
            // the placed types.
            defs: _,
            placed_decls,
            unplaced_types,
            unplaced_type_places,
            own_module_simple_names,
            contributions,
            declares_core_attribute_alias,
            // Compared by the `FoldContribution`, with `damage`, as
            // `self.extension_names()`.
            extension_names: _,
            // Compared here as the item count, and by the `FoldContribution`
            // through the derived indices.
            exports,
            // Equal on both sides, by `same_contribution`'s precondition.
            item_base: _,
            // Compared by the `FoldContribution` through the derived indices.
            export_decls: _,
            sig_screen,
            // Compared by the `FoldContribution`.
            sig_exports: _,
            // Compared by the `FoldContribution`, with `extension_names`, as
            // `self.extension_names()`.
            damage: _,
        } = self;
        DirectContribution {
            item_count: exports.items.len(),
            placed_decls: LaterFileDecls(placed_decls),
            unplaced_types,
            unplaced_type_places,
            own_module_simple_names,
            contributions,
            declares_core_attribute_alias: *declares_core_attribute_alias,
            sig_screen,
        }
    }

    /// Materialise the paired signature's stashed surface as **this**
    /// (implementation) file's contribution (Stage 2, conclusion 4:
    /// provenance = impl, def = sig): each [`SigExport`] becomes an
    /// [`ExportedItem`] appended after the implementation's own items — so
    /// the `ItemId` range, `item_base`, and `item_file_bases` all stay
    /// impl-attributed and monotonic — with its `def` redirected cross-file
    /// to the signature slot's arena (`sig_idx`), plus the matching `Item`
    /// [`ExportDecl`] the boundary derivation folds. Called by the project
    /// folds when the paired implementation's slot is reached; the screened
    /// derivation ([`FileExportIndices::derive`]) keeps exactly these
    /// sig-redirected identities while dropping the implementation's own.
    pub(super) fn append_signature_exports(
        &mut self,
        sig: &FileSurface,
        sig_idx: usize,
        names: &NameTable,
    ) {
        // A headerless pair's implicit filename module: publish its header
        // (FCS's `ComputeAnonModuleName` makes it a real, openable module),
        // which nothing on the implementation side does — its fragments are
        // anonymous. The signature's `[<AutoOpen>]` verdict is authoritative
        // either way (`FileExportIndices::derive` reads the screen), and an
        // implicit module is never auto-open.
        if let Some(screen) = &sig.sig_screen {
            for root in screen.roots.iter().filter(|r| r.implicit) {
                // The segments before the final module name are namespaces,
                // exactly as a written dotted `module Pn.Md` header
                // publishes them (`resolve.rs`'s header walk) — so the
                // recovery form `open Pn; Md.shown` reaches the export
                // (FCS-probed: it binds the `.fsi`).
                let mut prefix = DeclPath::new::<String>(names, &[]);
                for segment in root.path.iter().take(root.path.len().saturating_sub(1)) {
                    prefix = prefix.extended(names, std::slice::from_ref(segment));
                    self.export_decls.push(ExportDecl {
                        path: prefix.clone(),
                        pos: DeclPos::Signature(TextSize::from(0)),
                        anonymous_root: false,
                        kind: ExportDeclKind::Namespace,
                    });
                }
                self.export_decls.push(ExportDecl {
                    path: DeclPath::new(names, &root.path),
                    pos: DeclPos::Signature(TextSize::from(0)),
                    anonymous_root: false,
                    kind: ExportDeclKind::Module {
                        header: true,
                        auto_open: false,
                        private: false,
                    },
                });
            }
        }
        for ex in &sig.sig_exports {
            let item_idx = self.exports.items.len();
            let item_id = ItemId::new(self.item_base as usize + item_idx);
            self.exports.items.push(ExportedItem {
                name: ex.name.clone(),
                qualified: ex.qualified.then(|| ex.path.clone()),
                id: item_id,
                def: ExportDef::Sig {
                    file: sig_idx,
                    def: ex.def,
                },
                case: ex.case,
                access_root_len: ex.access_root_len,
                // A signature type exports its cases only when every
                // accessibility token on it is `internal` or `public`
                // ([`collect_sig_container_exports`](super::collect_sig_container_exports)),
                // so no signature-derived case has a `private` representation.
                repr_access_root: None,
                attributed: ex.attributed,
                case_attributes: ex.case_attributes,
                under_attributed_module: ex.under_attributed_module,
            });
            self.export_decls.push(ExportDecl {
                path: ex.path.clone(),
                pos: DeclPos::Signature(ex.pos),
                anonymous_root: false,
                kind: ExportDeclKind::Item {
                    item: Some(item_idx),
                    type_qualified: ex.type_qualified.clone(),
                },
            });
        }
    }
}

/// What the incremental Compile-order fold compares of one file to decide
/// whether the files after it may be reused
/// ([`FileSurface::same_contribution`]), built by
/// [`FileSurface::fold_contribution`]: one field for each part of the
/// [`FileSurface`] that the fold's transition reads, holding the part itself
/// or the projection of it that the transition reads. The relation is
/// [`Self::agrees`]: every [`FoldField`] agrees, each by its field's own
/// equality (the placed types compare as their [`LaterFileType`]s,
/// [`LaterFileDecls`]).
///
/// [`ProjectItems::extend_with`] folds [`Self::direct`] itself, so for those
/// parts what is compared and what is folded are one value. For the rest,
/// `resolve_incremental_diff.rs` holds this to the fold in both directions:
/// `incremental_equals_batch` fails when a part the fold reads is missing
/// here (a stale suffix is reused), and `body_edit_preserves_full_suffix_reuse`
/// fails when a part that an edit moving only positions changes is here (the
/// suffix is refolded for nothing). Which [`FoldField`]s the first direction
/// sees, each measured by leaving that field out of the comparison, is
/// pinned by `fold_field_census.rs`.
///
/// What is not yet true of it:
///
/// - The fold does not consume all of it. `extend_with` derives its export
///   indices from the [`FileSurface`] rather than reading
///   [`Self::export_indices`].
///   [`FoldState::advance`](super::FoldState::advance) reads the surfaces'
///   [`FileSurface::extension_names()`] (the file's and its paired
///   signature's) and the paired signature's [`FileSurface::sig_screen`],
///   which it passes to the implementation's `extend_with`; `FoldSlot::complete`
///   (`resolve.rs`) reads the paired signature's `sig_screen` and
///   [`FileSurface::sig_exports`]. None of them reads this value, so for
///   those parts only the differentials tie what is compared here to what is
///   read.
/// - For the implementation a signature screens, `extend_with` folds
///   [`FileExportIndices::from_decls_screened`], under the signature's screen
///   and the trust the accumulator gives its attribute spellings, while
///   [`Self::export_indices`] is the unscreened [`FileExportIndices::from_decls`].
/// - What `advance` reads of the Compile slot rather than of the surface is
///   outside it. The fold compares those inputs as a value of their own
///   (`SlotInputs` in `resolve.rs`: the pairing partner, whether the file is
///   a signature or an implementation, whether it is headerless, and its
///   qualified name of file), and the paired signature's surface at the
///   signature's own slot.
#[derive(Debug)]
pub(super) struct FoldContribution<'a> {
    /// The part [`ProjectItems::extend_with`] folds as it is.
    direct: DirectContribution<'a>,
    /// [`FileExportIndices::from_decls`] of the file's decls and the items
    /// they point at: what `ProjectItems::extend_with` (`resolve/model.rs`)
    /// folds into the accumulator's cross-file indices for a file no signature
    /// screens. It reads a decl's `pos` only as its rank among the file's
    /// positions ([`decl_ordinals`]), so an edit that moves declarations
    /// without reordering them leaves it equal.
    export_indices: FileExportIndices,
    /// A signature's stashed exports: `FoldSlot::complete` (`resolve.rs`)
    /// appends them to the paired implementation's surface
    /// ([`FileSurface::append_signature_exports`]), every field of each one
    /// copied into an item or a decl. That stored surface is part of the
    /// implementation's [`ResolvedFile`], so a reused implementation equals a
    /// rebuilt one only when these are equal, positions included.
    sig_exports: &'a [SigExport],
    /// [`FileSurface::extension_names()`], the damaged text's included:
    /// `FoldState::advance` (`resolve.rs`) adds them to the threaded union,
    /// at the file's own slot or, for a paired signature, at its
    /// implementation's.
    extension_names: ExtensionNames,
}

/// The part of a file's [`FoldContribution`] that
/// [`ProjectItems::extend_with`] folds as it is, built by
/// [`FileSurface::direct_contribution`]: the surface fields it copies or
/// merges into the accumulator, borrowed, and the projection of its placed
/// types that it copies. `extend_with` reads these parts of a file only
/// through this value ([`ProjectItems::fold_direct`] destructures it), so a
/// part it folds cannot be missing from the comparison.
#[derive(Debug)]
pub(super) struct DirectContribution<'a> {
    /// How many items the file exports: `fold_direct` advances the
    /// accumulator's item count by it, so it is the base of every later
    /// file's [`ItemId`]s.
    item_count: usize,
    /// Each placed type's [`LaterFileType`], in walk order: `fold_direct`
    /// copies them, with their positions, into
    /// [`ProjectItems::earlier_types`] and
    /// [`ProjectItems::earlier_type_arities`].
    placed_decls: LaterFileDecls<'a>,
    /// `fold_direct` adds an unplaced entry per declaration to
    /// [`ProjectItems::earlier_types`] and
    /// [`ProjectItems::earlier_type_arities`].
    unplaced_types: &'a HashMap<String, usize>,
    /// `fold_direct` gives these places to the unplaced entries of
    /// [`ProjectItems::earlier_type_arities`].
    unplaced_type_places: &'a TypePlaces,
    /// `fold_direct` adds these to
    /// [`ProjectItems::project_module_simple_names`].
    own_module_simple_names: &'a HashSet<String>,
    /// `fold_direct` merges these into the accumulator's root,
    /// custom-operation, extension-static and open contributions and its two
    /// alias flags.
    contributions: &'a FileContributions,
    /// `fold_direct` ors it into
    /// [`ProjectItems::core_attribute_alias_declared`].
    declares_core_attribute_alias: bool,
    /// A signature's screen: `fold_direct` pushes it into
    /// [`ProjectItems::sig_screens`] at the signature's slot when an
    /// implementation pairs with it. `FoldState::advance` (`resolve.rs`)
    /// passes the surface's own copy to that implementation's `extend_with`.
    sig_screen: &'a Option<Arc<SigScreen>>,
}

impl FoldContribution<'_> {
    /// Whether `self` and `other` agree on every [`FoldField`] that
    /// `comparison` compares, compared in the order of [`FoldField::ALL`].
    pub(super) fn agrees(&self, other: &FoldContribution<'_>, comparison: FoldComparison) -> bool {
        FoldField::ALL
            .iter()
            .filter(|field| comparison.compares(**field))
            .all(|field| field.agrees(self, other))
    }
}

/// Which [`FoldField`]s [`FileSurface::same_contribution`] compares.
///
/// The incremental fold compares every one ([`Self::EveryField`]). Builds
/// with the `test-support` feature also have `AllBut`, which leaves
/// one field out of the comparison, so that a test can measure whether its
/// incremental ≡ batch properties see that field
/// (`tests/all/fold_field_census.rs`). It is a value each fold is called
/// with, never a setting the process holds, so a fold run with one field
/// left out changes no other fold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FoldComparison {
    /// Every field in [`FoldField::ALL`].
    EveryField,
    /// Every field but this one.
    #[cfg(feature = "test-support")]
    AllBut(FoldField),
}

impl FoldComparison {
    /// Whether this comparison compares `field`.
    #[cfg_attr(
        not(feature = "test-support"),
        expect(
            unused_variables,
            reason = "only `AllBut`, a test-support variant, reads the field"
        )
    )]
    fn compares(self, field: FoldField) -> bool {
        match self {
            FoldComparison::EveryField => true,
            #[cfg(feature = "test-support")]
            FoldComparison::AllBut(skipped) => field != skipped,
        }
    }
}

/// Declares [`FoldField`] and its [`FoldField::ALL`] from one list of
/// variants, so `ALL` holds every variant, in declaration order.
macro_rules! fold_field_enum {
    ($($(#[$doc:meta])* $field:ident,)*) => {
        /// One field of a [`FoldContribution`], its [`DirectContribution`]'s
        /// fields each its own: [`FoldContribution::agrees`] is "every field
        /// agrees", each by [`FoldField::agrees`].
        // Public only through `test_support::fold_field`, for the census; its
        // docs and its variants' name the crate-private contribution it is a
        // field of, which the private-items doc build documents and resolves.
        #[cfg_attr(
            feature = "test-support",
            allow(rustdoc::private_intra_doc_links)
        )]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum FoldField {
            $($(#[$doc])* $field,)*
        }

        impl FoldField {
            /// Every field, in declaration order.
            pub const ALL: [FoldField; [$(FoldField::$field),*].len()] =
                [$(FoldField::$field),*];
        }
    };
}

fold_field_enum! {
    /// [`DirectContribution::item_count`].
    ItemCount,
    /// [`DirectContribution::placed_decls`].
    PlacedDecls,
    /// [`DirectContribution::unplaced_types`].
    UnplacedTypes,
    /// [`DirectContribution::unplaced_type_places`].
    UnplacedTypePlaces,
    /// [`DirectContribution::own_module_simple_names`].
    OwnModuleSimpleNames,
    /// [`DirectContribution::contributions`].
    Contributions,
    /// [`DirectContribution::declares_core_attribute_alias`].
    DeclaresCoreAttributeAlias,
    /// [`DirectContribution::sig_screen`].
    SigScreen,
    /// [`FoldContribution::export_indices`].
    ExportIndices,
    /// [`FoldContribution::sig_exports`].
    SigExports,
    /// [`FoldContribution::extension_names`].
    ExtensionNames,
}

impl FoldField {
    /// Whether `a` and `b` agree on this field, by the field's own equality.
    ///
    /// Every field of `a` is bound by name and each binding is read by one
    /// arm, so a field added to [`FoldContribution`] or
    /// [`DirectContribution`] fails to compile here (an unlisted field) or
    /// under `-D warnings` (an unread binding) until an arm, and so a
    /// variant, compares it.
    fn agrees(self, a: &FoldContribution<'_>, b: &FoldContribution<'_>) -> bool {
        let FoldContribution {
            direct:
                DirectContribution {
                    item_count,
                    placed_decls,
                    unplaced_types,
                    unplaced_type_places,
                    own_module_simple_names,
                    contributions,
                    declares_core_attribute_alias,
                    sig_screen,
                },
            export_indices,
            sig_exports,
            extension_names,
        } = a;
        let direct = &b.direct;
        match self {
            FoldField::ItemCount => *item_count == direct.item_count,
            FoldField::PlacedDecls => *placed_decls == direct.placed_decls,
            FoldField::UnplacedTypes => *unplaced_types == direct.unplaced_types,
            FoldField::UnplacedTypePlaces => *unplaced_type_places == direct.unplaced_type_places,
            FoldField::OwnModuleSimpleNames => {
                *own_module_simple_names == direct.own_module_simple_names
            }
            FoldField::Contributions => *contributions == direct.contributions,
            FoldField::DeclaresCoreAttributeAlias => {
                *declares_core_attribute_alias == direct.declares_core_attribute_alias
            }
            FoldField::SigScreen => *sig_screen == direct.sig_screen,
            FoldField::ExportIndices => *export_indices == b.export_indices,
            FoldField::SigExports => *sig_exports == b.sig_exports,
            FoldField::ExtensionNames => *extension_names == b.extension_names,
        }
    }
}

/// The result of resolving a single file: the definition arena, a map from each
/// name-use range to its [`Resolution`], and the items the file exports.
///
/// [`PartialEq`] is by *value* — two `ResolvedFile`s are equal when their whole
/// modelled content matches (the resolutions map, binder arena, exports, every
/// threaded field, and diagnostics), independent of the source-tree instance
/// they were resolved from. This is what lets the incremental fold be
/// differentially tested against the cold fold (`incremental ≡ batch`): two
/// independent parses of the same text resolve to *equal* files even though
/// their syntax nodes differ by identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedFile {
    /// The file's local defs ([`DefSpace::Local`]):
    /// the binders the walk interned inside expressions. Its declaration
    /// defs are its surface's ([`FileSurface::defs`]).
    pub(super) local_defs: SpaceDefs,
    /// What later files may read of this one ([`FileSurface`]).
    pub(super) surface: FileSurface,
    /// Every resolved occurrence (uses *and* the binders' own self-references),
    /// keyed by the occurrence's source range.
    pub(super) resolutions: HashMap<TextRange, Resolution>,
    /// The subset of [`Self::resolutions`] whose occurrence is an **or-pattern
    /// alias**: a later alternative's spelling of a name the first alternative
    /// binds (`A v | B v` — the second `v`). Its resolution is the canonical
    /// binder, exactly as an ordinary use of it would be.
    ///
    /// The set exists because such an occurrence sits in *binding* position
    /// while resolving elsewhere, which no other occurrence does — and a
    /// consumer diffing us against FCS has to know: FCS reports these for an
    /// ordinary name but is **silent** for one starting with `_`, so a
    /// comparison that read the occurrence as a plain use would score our
    /// correct answer as a resolution the oracle contradicts.
    pub(super) or_pattern_aliases: HashSet<TextRange>,
    /// The ranges of binders the walk knows are there but does not intern: it
    /// puts a declining entry for the name in scope instead, so every use the
    /// binder captures declines rather than reaching an outer same-named
    /// target. A binder FCS reports that is in neither this set nor
    /// [`Self::defs`] is one the walk does not know about at all.
    pub(super) opaque_binders: HashSet<TextRange>,
    /// The parts of the file whose binders the walk knows it does not walk
    /// ([`OpaqueRegion`]).
    pub(super) opaque_regions: Vec<OpaqueRegion>,
    /// The *type* each written attribute resolved to (EX-3 §2(d),
    /// `docs/extension-scope-enumeration-plan.md`), keyed by the written
    /// attribute name's range (the full dotted path, matching FCS's
    /// `rangeOfLid`). Kept apart from [`Self::resolutions`] — the attribute
    /// name is a *type* use resolved through FCS's suffix-first candidate
    /// order, a different query than the ranges the main map's differentials
    /// pin. [`Resolution::Entity`] / [`Resolution::Local`] are commitments
    /// (certain-implies-exact against the `attrs` oracle);
    /// [`Resolution::Deferred`] makes no claim; an attribute neither candidate
    /// matches is *absent* (FCS errors and sinks nothing there).
    pub(super) attribute_resolutions: HashMap<TextRange, Resolution>,
    /// What FCS's record-label table answers at each member-access label the
    /// walk could answer for, keyed by the label token's range
    /// ([`Self::field_label_on_unknown_receiver`]).
    pub(super) field_labels: HashMap<TextRange, FieldLabelEntry>,
    /// The abbreviation-declared subset of [`Prescan::own_type_simple_names`](super::prescan::Prescan::own_type_simple_names) —
    /// a committed [`Resolution::Local`] attribute resolution of such a name
    /// may alias `ExtensionAttribute`, so [`Self::attribute_may_be`] treats it
    /// as possibly any attribute.
    pub(super) own_abbrev_type_simple_names: HashSet<String>,
    /// Each placed declaration's position in [`FileSurface::placed_decls`], by its
    /// def: how [`Self::placed_decl_index`] finds a type without a scan per
    /// use. `None` for the file of a surface walk
    /// ([`surface_file`](super::surface_file)), which lends only its surface.
    pub(super) placed_decl_of_def: Option<HashMap<DefId, usize>>,
    /// The file-wide unknowables the walk raised ([`Unknowables`]), read
    /// through [`Self::opens_unenumerated`].
    pub(super) unknowables: Unknowables,
    /// The union of [`FileSurface::extension_names()`] over every **preceding**
    /// Compile-order file, stamped by the fold; empty for a single-file
    /// caller.
    pub(super) preceding_extension_names: ExtensionNames,
    /// The file's declared project **namespace** paths (`["Outer", "Inner"]`),
    /// from its `namespace` header(s), each with its ancestor prefixes. Retained
    /// as a file-level fact because the OV-6 extension gate reads it through the
    /// public [`Self::namespace_paths`] accessor (`crates/sema/src/infer/extension_scope.rs`); the
    /// *cross-file* namespace index now derives from the `Namespace`
    /// [`ExportDecl`]s (see [`ProjectItems::extend_with`]).
    pub(super) namespace_paths: Vec<Vec<String>>,
    /// EX-2 (`docs/extension-scope-enumeration-plan.md`): the **assembly**
    /// namespace paths this file's explicit `open <namespace>` clauses bring into
    /// scope. The overload engine's extension-absence gate asks the same
    /// `extension_named_in_scope` query about these as about the file's declared
    /// namespace chain — an extension in an opened assembly namespace is in scope
    /// exactly as one in an enclosing namespace is. See
    /// [`Resolver::open_extension_namespaces`](super::state::Resolver).
    pub(super) open_extension_namespaces: Vec<Vec<String>>,
    /// The [`ActivePatternShape`] of each same-file active-pattern recognizer,
    /// keyed by each of its per-case *use def ids* (the `Resolution::Local`
    /// identity a case use resolves to). Read through
    /// [`Self::active_pattern_shape`]; see
    /// [`Output::active_pattern_shape`](crate::resolve::output::Output::active_pattern_shape).
    pub(super) active_pattern_shape: HashMap<DefId, ActivePatternShape>,
    /// Always-sound semantic diagnostics found while walking the file (today
    /// only `use rec`; see [`SemaDiagnostic`]). Source-ordered.
    pub(super) diagnostics: Vec<SemaDiagnostic>,
    /// The **resolution-explain trace**: every `open` in the file with the
    /// opaque-open flags it set ([`ResolutionTrace`]). Purely diagnostic — no
    /// cross-file fold or use-site resolver reads it — so it is excluded from
    /// [`FileSurface::same_contribution`]; deterministic from source, so it does
    /// not perturb the `incremental ≡ batch` value-equality differential. Read
    /// through [`Self::resolution_trace`].
    pub(super) resolution_trace: ResolutionTrace,
    /// The **decline census**: which guard declined each declined occurrence,
    /// and the ladder tier it spoke from, keyed by the occurrence's source range
    /// exactly as [`Self::resolutions`] is. Read through
    /// [`Self::decline_site`].
    ///
    /// Purely diagnostic, on the same terms as [`Self::resolution_trace`]: no
    /// cross-file fold or use-site resolver reads it, so it is excluded from
    /// [`FileSurface::same_contribution`]; and it is deterministic from source,
    /// so it does not perturb the `incremental ≡ batch` value-equality
    /// differential. It is the *per-token* half the per-open
    /// [`ResolutionTrace`] cannot supply.
    pub(super) decline_sites: HashMap<TextRange, DeclineSite>,
    /// What the parser had to recover from in this file.
    ///
    /// Unlike [`Self::decline_sites`] and [`Self::resolution_trace`], which are
    /// documented as purely diagnostic, this one is **load-bearing**:
    /// [`crate::infer_file`] reads it to decide whether a declaration's syntax
    /// may be believed, so a caller that supplies
    /// [`SyntaxRecovery::Unretained`] gets a quieter answer, not merely a
    /// thinner report.
    ///
    /// It is deliberately *not* part of
    /// [`FileSurface::same_contribution`]: recovery gates what this file
    /// commits about itself, never what it exports, so a later file's fold
    /// slot cannot observe it.
    pub(super) recovery: SyntaxRecovery,
}

/// Build the end-offset index a token classifier queries, from a set of
/// resolved occurrences and a per-resolution classify function. The shared core
/// of [`ResolvedFile::token_classifier`] and [`ResolvedProject::token_classifier`]:
/// index each *committed* occurrence by its **end** offset, keeping the widest
/// (smallest-start) occurrence ending there, so a qualified tail token maps to
/// the whole dotted path it closes while a qualifier head keeps its own segment.
/// Built once (O(occurrences)). The two callers differ only in `classify` — a
/// single file classifies from its own arena; a project also follows a cross-file
/// `Item` to its declaring file.
///
/// Returning the *owned* index — rather than a closure over it — is what keeps
/// the public classifiers detached: `classify` borrows the resolved file, but the
/// returned `HashMap` does not, so [`end_index_classifier`] can wrap it into an
/// `impl Fn(..) + use<>` that outlives the file it was built from.
fn build_end_index(
    occurrences: &HashMap<TextRange, Resolution>,
    classify: impl Fn(Resolution) -> Option<SemanticClass>,
) -> HashMap<TextSize, (TextSize, SemanticClass)> {
    let mut by_end: HashMap<TextSize, (TextSize, SemanticClass)> = HashMap::default();
    for (occ, res) in occurrences {
        if let Some(class) = classify(*res) {
            let entry = by_end.entry(occ.end()).or_insert((occ.start(), class));
            if occ.start() < entry.0 {
                *entry = (occ.start(), class);
            }
        }
    }
    by_end
}

/// Wrap an owned end-offset index (from [`build_end_index`]) into a token
/// classifier: each query is O(1). The `+ use<>` bound keeps the opaque return
/// type precisely captured — it owns `by_end` and borrows nothing, so callers may
/// retain the classifier after the resolved file it was built from is dropped, or
/// require a `'static` classifier.
fn end_index_classifier(
    by_end: HashMap<TextSize, (TextSize, SemanticClass)>,
) -> impl Fn(TextRange) -> Option<SemanticClass> + use<> {
    move |token: TextRange| {
        by_end
            .get(&token.end())
            // The occurrence ending here must contain the token — always true for
            // a segment of a qualified path; guarded defensively.
            .and_then(|&(start, class)| (start <= token.start()).then_some(class))
    }
}

impl ResolvedFile {
    /// No range this file records splits a glued `(*)`: each holds the whole
    /// three-character name FCS ranges it over, or none of it. A range that
    /// splits one was read off the bare `*` token where every other reading of
    /// it is FCS's ([`FcsRange`](crate::FcsRange)), so its binder and its uses
    /// would be keyed apart. `clippy.toml` bans the raw token range; this
    /// checks what the ban cannot see, a range built from offsets.
    ///
    /// Debug-only: every test in the workspace and every corpus sweep runs it.
    pub(super) fn debug_assert_no_range_splits_a_glued_star(
        &self,
        root: &borzoi_cst::syntax::SyntaxNode,
    ) {
        if !cfg!(debug_assertions) {
            return;
        }
        use crate::FcsRange as _;
        use borzoi_cst::syntax::SyntaxKind;
        let glued: Vec<TextRange> = root
            .tokens_where(|k| k == SyntaxKind::IDENT_TOK)
            .filter(|t| t.text() == "*")
            .map(|t| t.fcs_range())
            .filter(|r| r.len() == TextSize::from(3))
            .collect();
        if glued.is_empty() {
            return;
        }
        let ranges = self
            .resolutions
            .keys()
            .chain(self.attribute_resolutions.keys())
            .chain(self.decline_sites.keys())
            .chain(self.field_labels.keys())
            .chain(&self.opaque_binders)
            .chain(&self.or_pattern_aliases)
            .copied()
            .chain(
                self.surface
                    .defs
                    .iter()
                    .chain(self.local_defs.iter())
                    .map(|d| d.range),
            );
        for range in ranges {
            for g in &glued {
                debug_assert!(
                    range.intersect(*g).is_none_or(|i| i.is_empty()) || range.contains_range(*g),
                    "{range:?} splits the glued `(*)` at {g:?}"
                );
            }
        }
    }

    /// What this file contributes to later files.
    pub fn surface(&self) -> &FileSurface {
        &self.surface
    }

    /// The [`ResolvedFile`] a `.fsi` **signature file** occupies a Compile
    /// slot with (`docs/fsi-signature-restriction-plan.md`): no resolutions
    /// and no exports of its own — it owns no `ItemId` range (`item_base` is
    /// the running count, its range empty) — only its screen, the arena of
    /// its exported idents' binders, and the stashed surface the paired
    /// implementation's slot materialises
    /// ([`FileSurface::append_signature_exports`]).
    pub(super) fn signature_slot(
        item_base: u32,
        screen: Arc<SigScreen>,
        defs: DefArena,
        sig_exports: Vec<SigExport>,
    ) -> ResolvedFile {
        let (declaration_defs, local_defs) = defs.into_spaces();
        ResolvedFile {
            local_defs,
            surface: FileSurface {
                defs: declaration_defs,
                placed_decls: Vec::new(),
                // Filled by the fold from the signature's own declarations.
                unplaced_types: HashMap::default(),
                unplaced_type_places: HashMap::default(),
                own_module_simple_names: HashSet::default(),
                contributions: FileContributions::default(),
                declares_core_attribute_alias: false,
                // Filled from the signature's own syntax by `signature_slot`.
                extension_names: ExtensionNames::default(),
                exports: ExportedItems::default(),
                item_base,
                export_decls: Vec::new(),
                sig_screen: Some(screen),
                sig_exports,
                // Read with the extension names, by `signature_slot`.
                damage: None,
            },
            resolutions: HashMap::default(),
            or_pattern_aliases: HashSet::default(),
            opaque_binders: HashSet::default(),
            // The walk declines every binder of a signature file but its
            // explicit type parameters.
            opaque_regions: vec![OpaqueRegion::WholeFile],
            attribute_resolutions: HashMap::default(),
            field_labels: HashMap::default(),
            own_abbrev_type_simple_names: HashSet::default(),
            placed_decl_of_def: Some(HashMap::default()),
            unknowables: Unknowables::default(),
            preceding_extension_names: ExtensionNames::default(),
            namespace_paths: Vec::new(),
            open_extension_namespaces: Vec::new(),
            active_pattern_shape: HashMap::default(),
            diagnostics: Vec::new(),
            resolution_trace: ResolutionTrace::default(),
            decline_sites: HashMap::default(),
            // A signature file's slot contributes a screen, exports and
            // extension names, never an inferred type. The fold sets the
            // signature's own reading (`signature_slot`); until then, the
            // value that claims the least.
            recovery: SyntaxRecovery::Unretained,
        }
    }

    /// The resolution recorded at `range`, if any occurrence was resolved
    /// there. A binder's own defining range resolves to itself, so this answers
    /// go-to-definition for both references and definitions.
    pub fn resolution_at(&self, range: TextRange) -> Option<Resolution> {
        self.resolutions.get(&range).copied()
    }

    /// The file's resolution-explain trace — every `open` with how it perturbs
    /// later resolution (see [`ResolutionTrace`]). Pair it with
    /// [`Self::resolution_at`] to investigate *why* a name deferred: a
    /// `Deferred(QualifiedAccess)` head and an [`OpenTrace`] whose
    /// [`opacity`](OpenTrace::opacity)
    /// [`perturbs_resolution()`](OpenOpacity::perturbs_resolution) are the
    /// candidate correlation (which open — if any — gated it is for the caller
    /// to judge; see [`ResolutionTrace`]).
    pub fn resolution_trace(&self) -> &ResolutionTrace {
        &self.resolution_trace
    }

    /// Which guard declined the occurrence at `range`, and the ladder tier it
    /// spoke from — the per-token complement of [`Self::resolution_trace`]'s
    /// per-open view, which can say only that *some* open in the file perturbs
    /// resolution and leaves the correlation to the caller.
    ///
    /// **A site is a claim; its absence is not.** When one is present it names
    /// the guard that declined, and that is what a consumer may rely on.
    /// Absence means only that the census did not attribute this occurrence —
    /// which covers three quite different things: it resolved, nothing in the
    /// model resolves *or shadows* it, or it declined for a reason no guard on
    /// the attributed paths accounts for.
    ///
    /// The scope is deliberate rather than provisional. The census exists to
    /// price changes to the referenced-assembly precedence ladder, so it
    /// attributes what that ladder and its pre-walk gates do — every branch of
    /// `decide_type_path`, the value/member walk, the attribute candidates, the
    /// `Type.Case` pattern walk, and the incomplete-projection seal — and the
    /// guards a **bare** name meets in scope: an opened entry an opaque `open`
    /// withdrew, one a later open's generation barrier staled, one an `open`
    /// put in scope already declining (an assembly union case, an overload
    /// set, an undecidable fold), and a name an implicitly opened assembly
    /// surface supplies that sema folds no entry for. It does **not**
    /// attribute a bare name nothing binds at all: an opaque `open` being live
    /// is not evidence that it is why *this* name found nothing, and
    /// attributing it would inflate every count with declines no ladder change
    /// can move.
    ///
    /// A decline of a dotted path answers at **one** range: the whole written
    /// path, which is what FCS's `rangeOfLid` names it by. No individual
    /// segment does, not even the head — every segment of a dotted path defers
    /// on its own account whatever the guard did, so answering there would
    /// price a guard by the path's length.
    ///
    /// A consumer counting declines should therefore carry an explicit
    /// *unattributed* bucket rather than treating absence as zero. What the
    /// type system does enforce is the other direction: [`DeclineCause`] is
    /// total over the decline sites that do report, so a new branch on an
    /// attributed path cannot compile without naming its cause.
    ///
    /// Purely diagnostic: nothing in the resolver reads a site back, and the
    /// [`Resolution`] at `range` is what it would be were no census kept.
    pub fn decline_site(&self, range: TextRange) -> Option<DeclineSite> {
        self.decline_sites.get(&range).copied()
    }

    /// What the parser had to recover from, as supplied to [`crate::resolve_file`].
    pub fn recovery(&self) -> &SyntaxRecovery {
        &self.recovery
    }

    /// Every recorded decline, in arbitrary order — for a census that counts
    /// causes over a whole file or corpus rather than asking about one range.
    pub fn decline_sites(&self) -> impl Iterator<Item = (TextRange, DeclineSite)> + '_ {
        self.decline_sites.iter().map(|(&r, &s)| (r, s))
    }

    /// Every answer this file **commits** at `range`, whichever map holds it.
    ///
    /// Name resolution records into two range-keyed maps — ordinary occurrences
    /// and attribute types, which answer FCS's suffix-first candidate walk and
    /// so are kept apart. Both are served to users: the LSP navigates an
    /// attribute name through the second one exactly as it navigates any other
    /// name. A differential asking what this file claims must therefore read
    /// **this**, not [`Self::resolution_at`]: reading one map alone reports a
    /// committed answer as silence, which is how a wrong answer goes
    /// uncompared. The maps answer at disjoint ranges (asserted in `finish`), so
    /// the union is unambiguous.
    ///
    /// Not exhaustive over the *crate*: member resolutions are produced by
    /// inference over a separate value (`Inferred::member_resolutions`) and are
    /// not reachable from a `ResolvedFile`.
    pub fn committed_resolution_at(&self, range: TextRange) -> Option<Resolution> {
        self.resolution_at(range)
            .or_else(|| self.attribute_resolution_at(range))
    }

    /// The type the attribute written at `range` resolved to, if the resolver
    /// made any claim there (see [`Self::attribute_resolutions`]).
    ///
    /// Answers only the attribute map; a caller asking what the file commits
    /// anywhere wants [`Self::committed_resolution_at`].
    pub fn attribute_resolution_at(&self, range: TextRange) -> Option<Resolution> {
        self.attribute_resolutions.get(&range).copied()
    }

    /// The record field FCS resolves the label written at `label` to **when
    /// the receiver's type is not known at the access**: a type variable, so
    /// FCS's member lookup on it finds nothing and it looks the label up in
    /// its record-label table, the latest declaration of the label winning
    /// (`ResolveExprDotLongIdent`, NameResolution.fs). `None` declines: the
    /// table's winner is not one the walk can name, something FCS consults
    /// before the table — an extension member of the label's name — may be in
    /// scope, or the file's recovery reading does not show it parsed cleanly
    /// up to the label (a recovered declaration's labels are FCS's to keep or
    /// drop).
    ///
    /// The answer is conditional: on a receiver whose type FCS knows, FCS
    /// looks the label up in that type instead, and this says nothing. Only
    /// a caller that knows the receiver is still a variable at the access may
    /// read it, as inference does.
    pub fn field_label_on_unknown_receiver(
        &self,
        label: TextRange,
        env: &AssemblyEnv,
    ) -> Option<FieldLabel> {
        let entry = self.field_labels.get(&label)?;
        (self.recovery.clean_before(label.end())
            && crate::infer::ExtensionScope::of(self).absent(
                env.extension_view(),
                &entry.name,
                false,
            ))
        .then_some(entry.label)
    }

    /// [`Self::field_label_on_unknown_receiver`] against an extension scope
    /// the caller has already built for this file.
    pub(crate) fn field_label_under(
        &self,
        label: TextRange,
        env: &AssemblyEnv,
        extensions: &crate::infer::ExtensionScope,
    ) -> Option<FieldLabel> {
        let entry = self.field_labels.get(&label)?;
        (self.recovery.clean_before(label.end())
            && extensions.absent(env.extension_view(), &entry.name, false))
        .then_some(entry.label)
    }

    /// The full written-attribute-range→[`Resolution`] map (EX-3 §2(d)).
    pub fn attribute_resolutions(&self) -> &HashMap<TextRange, Resolution> {
        &self.attribute_resolutions
    }

    /// The extension-member names this file may declare: what its tree
    /// declares (read off its syntax by `resolve::extension_names`), and, if
    /// the parser recovered from it, every name its damaged text spells
    /// (`resolve::extension_names::damage`).
    pub fn extension_names(&self) -> ExtensionNames {
        self.surface.extension_names()
    }

    /// The union of [`Self::extension_names`] over every preceding
    /// Compile-order file (empty for a single-file caller).
    pub fn preceding_extension_names(&self) -> &ExtensionNames {
        &self.preceding_extension_names
    }

    /// [`super::extension_names::file_extension_names`] of `root`, this
    /// file's tree, asking this file's attribute verdicts. An attribute with
    /// no verdict (the walk never reached it, or neither candidate names
    /// anything) may be either attribute: no verdict is no proof.
    pub(super) fn syntactic_extension_names(
        &self,
        root: &borzoi_cst::syntax::SyntaxNode,
        env: &AssemblyEnv,
    ) -> ExtensionNames {
        super::extension_names::file_extension_names(root, false, &|range, question| {
            !self.attribute_resolutions.contains_key(&range)
                || self.attribute_may_be(range, env, |h| {
                    env.is_extension_attribute(h)
                        || (question == MarkerQuestion::ExtensionOrAutoOpen
                            && env.is_auto_open_attribute(h))
                })
        })
    }

    /// Whether the attribute written at `range` (its name's range, the
    /// [`Self::attribute_resolutions`] key) may denote a type `is_target`
    /// picks out:
    ///
    /// - a [`Resolution::Deferred`] verdict may be anything;
    /// - a committed [`Resolution::Entity`] is the target exactly when
    ///   `is_target` says so, while an **abbreviation** may alias it (FCS
    ///   strips it before matching);
    /// - a committed [`Resolution::Local`] is its own tycon when the in-file
    ///   declaration is a concrete type, and may be anything when it is an
    ///   **abbreviation** (the resolver does not chase in-file targets);
    /// - no record at all means both candidates missed everywhere with no
    ///   shadow possible: FCS errors and binds nothing.
    ///
    /// `is_target` is only ever asked about a concrete type.
    pub fn attribute_may_be(
        &self,
        range: TextRange,
        env: &AssemblyEnv,
        is_target: impl Fn(EntityHandle) -> bool,
    ) -> bool {
        match self.attribute_resolutions.get(&range) {
            None => false,
            Some(Resolution::Deferred(_)) => true,
            Some(Resolution::Entity(h)) => env.is_abbreviation(*h) || is_target(*h),
            Some(Resolution::Local(id)) => self
                .own_abbrev_type_simple_names
                .contains(env.names().text(self.def(*id).name())),
            // No other variant is ever recorded for an attribute; if one
            // appears, defer rather than trust it.
            Some(_) => true,
        }
    }

    /// The full range→[`Resolution`] map.
    pub fn resolutions(&self) -> &HashMap<TextRange, Resolution> {
        &self.resolutions
    }

    /// Whether the occurrence at `range` is an **or-pattern alias**: a later
    /// alternative's spelling of a name the first alternative binds (the second
    /// `v` in `A v | B v`).
    ///
    /// F# gives an or-pattern one binding per name, so such an occurrence
    /// resolves to the first alternative's binder — [`Self::resolution_at`]
    /// returns exactly what it would for any other use of it. What this answers
    /// is the thing the resolution alone cannot: the occurrence is in *binding*
    /// position, so an oracle need not report it as a use. FCS does for an
    /// ordinary name and does not for one starting with `_`, so a differential
    /// must read the two the same way — as our claim about a binder, which the
    /// oracle is free to stay silent about.
    pub fn is_or_pattern_alias(&self, range: TextRange) -> bool {
        self.or_pattern_aliases.contains(&range)
    }

    /// The binder a [`DefId`] names: a declaration def from the surface, a
    /// local def from the file's own.
    pub fn def(&self, id: DefId) -> &Def {
        match id.space() {
            DefSpace::Declaration => &self.surface.defs[id],
            DefSpace::Local => &self.local_defs[id],
        }
    }

    /// Whether the walk declines every use spelled `name`, wherever it is: the
    /// spelling of a binding FCS synthesizes (`_arg1` for a parameter that is
    /// not a plain name, `doval@24`), which no walk models, so a binder of that
    /// name needs no def or scope entry of its own to be declined.
    ///
    /// `name` is FCS's display name, which quotes an identifier that needs it
    /// (``` ``doval@24`` ```); the quotes are not part of the name.
    pub fn declines_everywhere(name: &str) -> bool {
        let name = name
            .strip_prefix("``")
            .and_then(|n| n.strip_suffix("``"))
            .unwrap_or(name);
        super::lookup::is_synthesized_name(name)
    }

    /// The binders the walk knows are there but declines rather than interns —
    /// see the field's documentation.
    pub fn opaque_binders(&self) -> &HashSet<TextRange> {
        &self.opaque_binders
    }

    /// The parts of the file the walk does not walk, so knows every binder in
    /// them declines.
    pub fn opaque_regions(&self) -> &[OpaqueRegion] {
        &self.opaque_regions
    }

    /// Whether `range` is in a part of the file the walk does not walk.
    pub fn in_opaque_region(&self, range: TextRange) -> bool {
        self.opaque_regions.iter().any(|region| match region {
            OpaqueRegion::WholeFile => true,
            OpaqueRegion::Range(r) => r.contains_range(range),
        })
    }

    /// Every binder the walk interned: the declarations, then the locals, each
    /// in interning order.
    pub fn defs(&self) -> impl Iterator<Item = &Def> + '_ {
        self.surface.defs.iter().chain(self.local_defs.iter())
    }

    /// The defs the walk interned outside every expression
    /// ([`DefSpace::Declaration`]): what the file declares, without the
    /// locals its bodies bind.
    pub(crate) fn declaration_defs(&self) -> impl Iterator<Item = &Def> + '_ {
        self.surface.defs.iter()
    }

    /// The items this file exports.
    pub fn exports(&self) -> &ExportedItems {
        &self.surface.exports
    }

    /// The always-sound semantic diagnostics found in this file (today only
    /// `use rec`; see [`SemaDiagnostic`]), in source order.
    pub fn diagnostics(&self) -> &[SemaDiagnostic] {
        &self.diagnostics
    }

    /// The **assembly** namespace paths this file's explicit `open <namespace>`
    /// clauses bring into scope (EX-2 — see the field
    /// [`Self::open_extension_namespaces`]). The overload engine's
    /// extension-absence gate folds these into its in-scope namespace set.
    pub fn open_extension_namespaces(&self) -> &[Vec<String>] {
        &self.open_extension_namespaces
    }

    /// Whether some `open` in this file brings an extension surface the
    /// resolver does not enumerate, or may (an `open` in text the parser
    /// recovered from); the gate then declines every call.
    pub fn opens_unenumerated(&self) -> bool {
        self.unknowables.contains(Unknowable::UnenumeratedSurface) || self.damaged_open()
    }

    /// Whether the text the recovery reading reports damaged spells `open`:
    /// FCS may recover an `open` the parser dropped, of a namespace or module
    /// of either kind.
    fn damaged_open(&self) -> bool {
        self.surface.damage.as_ref().is_some_and(|d| d.opens)
    }

    /// The file's declared project **namespace** paths, each with its ancestor
    /// prefixes (`namespace A.B` ⇒ `["A"]`, `["A", "B"]`). The OV-6 extension gate
    /// folds these: F# treats a file's enclosing namespace as an extension-method
    /// scope with no explicit `open`, so a referenced assembly's extension in that
    /// namespace is in scope here.
    pub fn namespace_paths(&self) -> &[Vec<String>] {
        &self.namespace_paths
    }

    /// The project-global base of this file's items — the [`ItemId`] of its
    /// first export. See [`Self::item_base`].
    pub fn item_base(&self) -> u32 {
        self.surface.item_base
    }

    /// The in-file [`Def`] a resolution points at, if it points at a local or
    /// an item **of this file**. A cross-file [`Resolution::Item`] (handle
    /// outside this file's range), `Deferred`, and `Unresolved` return `None`;
    /// reach a cross-file item through [`ResolvedProject::item_def`].
    pub fn resolved_def(&self, res: Resolution) -> Option<&Def> {
        match res {
            Resolution::Local(id) => Some(self.def(id)),
            Resolution::Item(id) => {
                let local = id.index().checked_sub(self.surface.item_base as usize)?;
                let item = self.surface.exports.items.get(local)?;
                // A signature-derived export's def lives in the paired
                // `.fsi`'s arena — cross-file from here, like the handles
                // outside this file's range.
                let ExportDef::Own(def) = item.def else {
                    return None;
                };
                Some(self.def(def))
            }
            // An earlier file's type lives in that file's arena; reach it
            // through [`ResolvedProject::item_def`].
            Resolution::EarlierFileDecl { .. } => None,
            // `Entity` / `Member` resolve into referenced assemblies, not this
            // file's def arena; reach them through the [`AssemblyEnv`](crate::AssemblyEnv) the
            // resolution was produced against.
            Resolution::Entity(_)
            | Resolution::Member { .. }
            | Resolution::UnionCase { .. }
            | Resolution::Deferred(_)
            | Resolution::Unresolved => None,
        }
    }

    /// The [`ActivePatternShape`] of the same-file active-pattern recognizer a
    /// resolution names, if `res` is a case *use* of one. A module-level case use
    /// resolves to [`Resolution::Item`] (Stage 3a — one identity shared with
    /// cross-file uses), an anonymous-root / local one to [`Resolution::Local`];
    /// both key the stored shape by the case's use-def, so an `Item` is mapped to
    /// that def through this file's exports. `None` for any other resolution — a
    /// non-active-pattern binder, a **cross-file** item, a referenced-assembly
    /// entity, `Deferred`, `Unresolved`.
    pub fn active_pattern_shape(&self, res: Resolution) -> Option<ActivePatternShape> {
        match res {
            Resolution::Local(id) => self.active_pattern_shape.get(&id).copied(),
            // A same-file `Item` (a module-level AP case handle): map it to its
            // exported use-def, then the shape. A cross-file `Item` (out of this
            // file's range) is `None` — same-file-only, like `resolved_def`.
            Resolution::Item(id) => {
                let local = id.index().checked_sub(self.surface.item_base as usize)?;
                let item = self.surface.exports.items.get(local)?;
                let ExportDef::Own(def) = item.def else {
                    return None;
                };
                self.active_pattern_shape.get(&def).copied()
            }
            _ => None,
        }
    }

    /// The [`SemanticClass`] of the name occurrence at `range`, or `None` when
    /// we decline to classify it.
    ///
    /// We commit only where name resolution reaches a binder **of this file** (a
    /// [`Resolution::Local`] or a same-file [`Resolution::Item`]); a cross-file
    /// item, a referenced-assembly [`Resolution::Entity`] / [`Resolution::Member`],
    /// a [`Resolution::Deferred`], a [`Resolution::Unresolved`], and any range
    /// that resolved to nothing all decline. This is the same
    /// say-nothing-when-unsure contract [`Resolution`] itself keeps: a decline
    /// makes no claim, so the classification differential can hold every `Some`
    /// against FCS without a decline ever counting against us. Cross-file and
    /// cross-assembly commitments arrive with
    /// [`ResolvedProject`]-level classification in a later stage.
    pub fn classification_at(&self, range: TextRange) -> Option<SemanticClass> {
        self.class_of(self.resolution_at(range)?)
    }

    /// The [`SemanticClass`] a resolution commits to, or `None` where we decline.
    /// [`ResolvedFile::resolved_def`] is itself the commit gate: it yields a `Def` only
    /// for a [`Resolution::Local`] or a same-file [`Resolution::Item`], and
    /// `None` for a cross-file item, an `Entity` / `Member`, `Deferred`, and
    /// `Unresolved` — exactly the cases we decline.
    fn class_of(&self, res: Resolution) -> Option<SemanticClass> {
        Some(self.resolved_def(res)?.kind.semantic_class())
    }

    /// A token-oriented classifier: given an **identifier token** range, the
    /// [`SemanticClass`] of the (possibly qualified) name occurrence it belongs
    /// to. This is the entry point a semantic-token highlighter wants, and it
    /// differs from [`Self::classification_at`] in one way that matters: a
    /// *qualified* reference (`Color.Red`, `C.P`) records its resolution under
    /// the **whole dotted span** — which ends at the tail segment — while the
    /// lexer hands one token per segment. So the tail token (`Red`, `P`) has no
    /// exact key of its own (enum cases are require-qualified and member
    /// definitions are not self-recorded), and an exact lookup would decline it.
    ///
    /// The classifier keys each committed occurrence by its **end** offset,
    /// taking the widest (smallest-start) occurrence ending there — the full
    /// path a tail token closes. A qualifier head (`Color` in `Color.Red`) keeps
    /// its own occurrence, which ends at that segment. The index is built once
    /// (O(n) in the occurrence count); each query is O(1), so classifying a whole
    /// file's tokens stays linear rather than rescanning the map per token. Only
    /// occurrences we classify — an in-file binder, the same commit gate as
    /// [`Self::classification_at`] — enter it; a cross-file / referenced-assembly
    /// tail still declines, exactly as an exact lookup would.
    pub fn token_classifier(&self) -> impl Fn(TextRange) -> Option<SemanticClass> + use<> {
        end_index_classifier(build_end_index(self.resolutions(), |res| {
            self.class_of(res)
        }))
    }

    /// The [`DefId`] a resolution points at, if it names a local or an item
    /// **of this file** — the [`ResolvedFile::resolved_def`] companion that returns the
    /// identity rather than the [`Def`]. Used by inference to key a binder's
    /// inference variable by a stable handle so a value *use* can be unified
    /// with its binding. Same in-file restriction: a cross-file
    /// [`Resolution::Item`], `Entity`, `Member`, `Deferred`, and `Unresolved`
    /// return `None`.
    /// Whether the item handle `id` is one of **this file's** exports — its
    /// own top-level binding, whatever arena its def lives in (a
    /// signature-derived export's def is in the paired `.fsi`, but the handle
    /// is still this file's).
    pub fn owns_item(&self, id: ItemId) -> bool {
        id.index()
            .checked_sub(self.surface.item_base as usize)
            .is_some_and(|local| local < self.surface.exports.items.len())
    }

    /// The position of the declaration `def` among those this file places
    /// for later files — the `index` a later file's
    /// [`Resolution::EarlierFileDecl`] names it by — or `None` when `def` is
    /// not a declaration the walk placed.
    pub fn placed_decl_index(&self, def: DefId) -> Option<u32> {
        let index = *self
            .placed_decl_of_def
            .as_ref()
            .expect("a surface walk's file indexes no placed declaration")
            .get(&def)?;
        debug_assert_eq!(self.surface.placed_decls[index].def(), def);
        Some(u32::try_from(index).expect("more than u32::MAX types in a file"))
    }

    /// Each placed declaration's def, by its position: what a later file's
    /// [`Resolution::EarlierFileDecl`] `index` denotes.
    #[cfg(test)]
    pub(crate) fn placed_decl_defs(&self) -> impl Iterator<Item = DefId> + '_ {
        self.surface.placed_decls.iter().map(PlacedDecl::def)
    }

    /// Each placed type's position among the placed declarations, and its
    /// def.
    pub(crate) fn placed_type_entries(&self) -> impl Iterator<Item = (u32, DefId)> + '_ {
        self.surface
            .placed_decls
            .iter()
            .enumerate()
            .filter_map(|(index, decl)| {
                let t = decl.as_type()?;
                let index =
                    u32::try_from(index).expect("more than u32::MAX declarations in a file");
                Some((index, t.def))
            })
    }

    pub fn resolved_def_id(&self, res: Resolution) -> Option<DefId> {
        match res {
            Resolution::Local(id) => Some(id),
            Resolution::Item(id) => {
                let local = id.index().checked_sub(self.surface.item_base as usize)?;
                let item = self.surface.exports.items.get(local)?;
                item.def()
            }
            // Another file's arena.
            Resolution::EarlierFileDecl { .. }
            | Resolution::Entity(_)
            | Resolution::Member { .. }
            | Resolution::UnionCase { .. }
            | Resolution::Deferred(_)
            | Resolution::Unresolved => None,
        }
    }
}

/// The result of resolving a whole project: the per-file [`ResolvedFile`]s in
/// Compile order. Routes a project-global [`Resolution::Item`] to its declaring
/// file, which a single [`ResolvedFile`] cannot do for cross-file handles.
///
/// Each file is held behind an [`Arc`] so the incremental fold
/// ([`resolve_project_incremental`](super::resolve_project_incremental)) can
/// reuse an unchanged file's whole result with a refcount bump instead of a deep
/// clone of its resolution map, binder arena, and exports — the reuse must be
/// O(1) per file, or a keystroke would still pay O(project) to *copy* what it
/// avoided re-resolving. Equality is still by value ([`Arc`] delegates to the
/// pointee), so the `incremental ≡ batch` differential compares content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedProject {
    pub(super) files: Vec<Arc<ResolvedFile>>,
}

impl ResolvedProject {
    /// The same project with every id it holds of `from`'s name table
    /// translated to `to`'s, by spelling: what a comparison of two results
    /// computed against two tables compares.
    #[cfg(feature = "test-support")]
    pub(crate) fn rekey_names(&self, from: &NameTable, to: &NameTable) -> ResolvedProject {
        let rekey_kind = |kind: &ExportDeclKind| match kind {
            ExportDeclKind::Item {
                item,
                type_qualified,
            } => ExportDeclKind::Item {
                item: *item,
                type_qualified: type_qualified.as_ref().map(|p| p.rekey(from, to)),
            },
            ExportDeclKind::Extern { shadow } => ExportDeclKind::Extern {
                shadow: shadow.as_ref().map(|p| p.rekey(from, to)),
            },
            other => other.clone(),
        };
        ResolvedProject {
            files: self
                .files
                .iter()
                .map(|file| {
                    let mut file = ResolvedFile::clone(file);
                    for def in file
                        .surface
                        .defs
                        .iter_mut()
                        .chain(file.local_defs.iter_mut())
                    {
                        *def = def.rekey(from, to);
                    }
                    for decl in &mut file.surface.export_decls {
                        decl.path = decl.path.rekey(from, to);
                        decl.kind = rekey_kind(&decl.kind);
                    }
                    for item in &mut file.surface.exports.items {
                        item.name = item.name.rekey(from, to);
                        item.qualified = item.qualified.as_ref().map(|p| p.rekey(from, to));
                    }
                    for export in &mut file.surface.sig_exports {
                        export.name = export.name.rekey(from, to);
                        export.path = export.path.rekey(from, to);
                        export.type_qualified =
                            export.type_qualified.as_ref().map(|p| p.rekey(from, to));
                    }
                    Arc::new(file)
                })
                .collect(),
        }
    }

    /// The resolved files, in Compile order. Each is [`Arc`]-shared so a reused
    /// file (an incremental fold's unchanged file) is the *same* allocation as in
    /// the previous fold — [`Arc::ptr_eq`] against a prior result detects reuse.
    pub fn files(&self) -> &[Arc<ResolvedFile>] {
        &self.files
    }

    /// The resolved file at Compile-order index `idx`.
    pub fn file(&self, idx: usize) -> &ResolvedFile {
        &self.files[idx]
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The declaring file's Compile-order index and the [`Def`] an item handle
    /// names. Each file owns a contiguous [`ItemId`] range, so the owner is the
    /// file whose range contains the handle; a signature-derived export
    /// (`docs/fsi-signature-restriction-plan.md` Stage 2) redirects from the
    /// range-owning implementation to the paired `.fsi`'s def — provenance =
    /// impl, def = sig. An [`Resolution::EarlierFileDecl`] names its file and
    /// def directly. Returns `None` for any other resolution or an
    /// out-of-range handle.
    pub fn item_def(&self, res: Resolution) -> Option<(usize, &Def)> {
        item_def_in(&self.files, res)
    }

    /// project and its referenced assemblies**:
    ///
    /// - a *cross-file* reference — a name this file uses that an earlier
    ///   Compile-order file defines (a [`Resolution::Item`] whose binder lives
    ///   elsewhere) — is classified via its declaring file's binder;
    /// - a *referenced-assembly* reference — the type a qualified path roots at
    ///   ([`Resolution::Entity`]) or a member of it ([`Resolution::Member`]) —
    ///   is classified against `env` ([`AssemblyEnv::entity_class`] /
    ///   [`AssemblyEnv::member_class`]).
    ///
    /// `env` must be the [`AssemblyEnv`] the project was resolved against, so the
    /// handles its resolutions carry index into it.
    pub fn token_classifier(
        &self,
        file_idx: usize,
        env: &AssemblyEnv,
    ) -> impl Fn(TextRange) -> Option<SemanticClass> + use<> {
        let file = self.file(file_idx);
        end_index_classifier(build_end_index(file.resolutions(), |res| {
            // A `Local` or same-file `Item` classifies from this file's arena; a
            // cross-file `Item` follows to its declaring file's binder (`item_def`
            // handles same-file items too, so that arm only fires for `Local`s and
            // genuinely cross-file items); an `Entity` / `Member` classifies
            // against the referenced-assembly env.
            file.class_of(res)
                .or_else(|| self.item_def(res).map(|(_, def)| def.kind.semantic_class()))
                .or_else(|| match res {
                    Resolution::Entity(handle) => env.entity_class(handle),
                    Resolution::Member { parent, idx } => env.member_class(parent, idx),
                    Resolution::UnionCase { .. } => Some(SemanticClass::UnionCase),
                    _ => None,
                })
        }))
    }
}

/// [`ResolvedProject::item_def`] over any fold's outputs: it reads only each
/// file's [`FileSurface`], so the surface fold answers it too
/// ([`ProjectSurfaces::item_def`](super::ProjectSurfaces::item_def)).
pub(super) fn item_def_in<T: super::FoldOutput>(
    files: &[Arc<T>],
    res: Resolution,
) -> Option<(usize, &Def)> {
    let id = match res {
        Resolution::Item(id) => id,
        Resolution::EarlierFileDecl { file, index } => {
            let idx = file as usize;
            let surface = files.get(idx)?.surface();
            let def = surface.placed_decls.get(index as usize)?.def();
            return Some((idx, surface.def(def)?));
        }
        _ => return None,
    };
    // The per-file ranges partition the id space contiguously in Compile
    // order, so the first file whose range contains the handle is its
    // unique owner (an earlier file's `get` fails the upper bound).
    let (idx, item) = files.iter().enumerate().find_map(|(idx, f)| {
        let surface = f.surface();
        let local = id.index().checked_sub(surface.item_base as usize)?;
        surface.exports.items.get(local).map(|item| (idx, item))
    })?;
    match item.def {
        ExportDef::Own(def) => Some((idx, files[idx].surface().def(def)?)),
        ExportDef::Sig { file, def } => Some((file, files.get(file)?.surface().def(def)?)),
    }
}
