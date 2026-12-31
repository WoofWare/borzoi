//! Match names in an F# file to their declarations. [`resolve_file`] uses
//! earlier project declarations and the project's referenced assemblies.
//! [`resolve_project_files`] works through a project in compilation order.
//!
//! A missing answer doesn't establish a compiler error. For example, a name
//! absent from the file could come from a referenced assembly the resolver
//! couldn't read. The resolver can leave the name unrecorded or return
//! [`Resolution::Deferred`].
//!
//! # Names in patterns
//!
//! An upper-case pattern can introduce a new variable or refer to an existing
//! case. In `let f X = X`, the first `X` can bind a parameter. In `match x with
//! None -> None`, treating the pattern as a new binding would send
//! go-to-definition on the second `None` to the wrong place.
//!
//! [`crate::pattern_names`] marks these names as provisional. When the resolver
//! can't decide, it must avoid both inventing a binding and letting the body
//! refer to an outer name that the pattern could have hidden.

use crate::FcsRange as _;
use crate::hash::{HashMap, HashSet};
use crate::recovery::SyntaxRecovery;
use std::sync::Arc;

use borzoi_cst::syntax::{
    ActivePatName, AstNode, AttributeList, ExceptionDefnDecl, ImplFile, LongIdent, ModuleDecl,
    ModuleOrNamespace, ModuleOrNamespaceKind, Pat, SigDecl, SigFile, SyntaxKind, SyntaxNode,
    SyntaxToken, Type, TypeDefn, TypeDefnRepr,
};
use borzoi_cst::syntax::{TextRange, TextSize};

use crate::assembly_env::{AssemblyEnv, CoreDecl};
pub(crate) use crate::def::id_text;
use crate::def::{Def, DefArena, DefId, DefKind, DefSpace};
use crate::names::NameTable;
use crate::qnof::QualifiedNameOfFile;

mod assembly;
mod bindings;
mod container;
mod contributors;
mod custom_operations;
mod decl_path;
use decl_path::{DeclPath, ExportName};
use open_scope::OpenScope;
use prescan::Prescan;
use unknowables::Unknowable;
use windows::Windows;
mod decls;
mod exprs;
pub(crate) use exprs::named_arg_shape;
mod extension_names;
#[cfg(feature = "walk-audit")]
pub(crate) use extension_names::head_name_verdict;
mod indexes;
mod labels;
mod lexical;
mod lookup;
mod model;
mod name_order;
mod open_certify;
mod open_name_screen;
mod open_scope;
mod output;
mod path_set;
mod prescan;
mod rooting;
mod state;
#[cfg(feature = "surface-reference")]
mod surface_reference;
mod surfaces;
mod types;
mod unknowables;
#[cfg(test)]
mod unread_reference;
mod windows;

pub use extension_names::{ExtensionNames, NamesUnknowable};
use model::FoldComparison;
#[cfg(feature = "test-support")]
pub use model::FoldField;
pub use model::{
    CaseKind, ContributorKind, DeclineCause, DeclineSite, DeferredReason, ExportedItem,
    ExportedItems, FieldLabel, FileSurface, ItemId, OpaqueRegion, OpenOpacity, OpenTrace,
    ProjectItems, Resolution, ResolutionTrace, ResolvedFile, ResolvedProject,
};
pub use state::ActivePatternShape;
pub(crate) use state::ImplicitSeed;
use state::{Resolver, implicit_open_groups, implicit_shortening_prefixes};
#[cfg(feature = "test-support")]
pub(crate) use surfaces::surface_walks;
pub use surfaces::{
    ProjectSurfaces, TargetResolution, resolve_project_surfaces,
    resolve_project_surfaces_incremental, resolve_target,
};

/// `$body`, inside the `fold-counts` span `crate::fold_counts::$span` when that
/// feature is on. The value is `$body`'s; the span closes once it is computed.
macro_rules! fold_phase {
    ($span:ident, $body:expr) => {{
        #[cfg(feature = "fold-counts")]
        let _phase = tracing::trace_span!(crate::fold_counts::$span).entered();
        $body
    }};
}

/// Resolve names in one implementation file. Pass the recovery information from
/// the same parse. For a file on its own, use [`ProjectItems::default`]. Use
/// [`AssemblyEnv::default`] if the file has no references.
///
/// Use [`resolve_project_files`] to include declarations from earlier files or
/// to apply signatures. If the resolver can't choose a definition, it can
/// return [`Resolution::Deferred`] even for a valid name.
pub fn resolve_file(
    file: &ImplFile,
    preceding: &ProjectItems,
    assemblies: &AssemblyEnv,
    recovery: &SyntaxRecovery,
) -> ResolvedFile {
    let resolved = walk_file(file, preceding, assemblies, recovery, Walk::Full);
    #[cfg(feature = "surface-reference")]
    surface_reference::assert_surface_walk_agrees(file, preceding, assemblies, recovery, &resolved);
    resolved
}

/// Collect the declarations and other information that later files can use.
/// This gives the same [`FileSurface`] as [`resolve_file`] without resolving
/// names inside expressions.
pub fn surface_file(
    file: &ImplFile,
    preceding: &ProjectItems,
    assemblies: &AssemblyEnv,
    recovery: &SyntaxRecovery,
) -> FileSurface {
    walk_file(file, preceding, assemblies, recovery, Walk::Surface).surface
}

/// Whether a walk descends into expressions ([`Resolver::walk`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Walk {
    /// Every expression: the walk [`resolve_file`] publishes.
    Full,
    /// No expression: the walk [`surface_file`] publishes. Everything outside
    /// an expression is walked as [`Walk::Full`] walks it.
    Surface,
}

/// The walk behind [`resolve_file`] and [`surface_file`].
fn walk_file(
    file: &ImplFile,
    preceding: &ProjectItems,
    assemblies: &AssemblyEnv,
    recovery: &SyntaxRecovery,
    walk: Walk,
) -> ResolvedFile {
    #[cfg(feature = "fold-counts")]
    let _file_span = tracing::trace_span!(
        crate::fold_counts::FILE_SPAN,
        bytes = u64::from(u32::from(file.syntax().text_range().len()))
    )
    .entered();
    // Coarse phase spans (otel only) so a slow `resolve_file` on a large file
    // splits into resolver setup / the declaration walk / finish. Each guard is
    // dropped at its boundary so the phases sequence rather than nest; the whole
    // scaffolding is `#[cfg]`'d out (and `tracing`-free) in the default build.
    #[cfg(feature = "otel")]
    let _phase = tracing::info_span!("resolver_new").entered();
    let prescan = fold_phase!(
        PRESCAN_SPAN,
        prescan::Prescan::of(file, preceding, assemblies)
    );
    let mut r = Resolver::new(preceding, assemblies, &prescan, recovery, walk);
    #[cfg(feature = "otel")]
    drop(_phase);
    #[cfg(feature = "otel")]
    let _phase = tracing::info_span!("resolve_walk").entered();
    // The top-level value scope is *per container*, not one shared base frame: F#
    // merges same-named `namespace N` blocks and isolates distinct ones, and the
    // value-namespace entries that *can* sit at namespace level — union cases (and
    // later `exception` constructors) — must respect that. Each top-level block
    // activates its container's frame from [`Resolver::top_level`] (pushing it on
    // the scope stack) for the span of the block and stores it back after, so a
    // later same-named block re-takes the accumulated, position-ordered frame
    // while a distinct namespace gets a fresh one. A *nested* `module M = …`
    // pushes its own frame on top ([`Resolver::nested_module`]), so it sees the
    // enclosing container's bindings without leaking into it. The per-segment
    // qualification (`module *path*` for exports, `container_path`) is set per
    // module below and in `nested_module`.
    // The same-file `[<AutoOpen>]` type shadows each top-level block leaves
    // behind, by the block's path: a later block of the same namespace opens
    // those modules again.
    let mut block_auto_open_type_shadows = HashMap::default();
    for module in file.modules() {
        let block_key: Vec<String> = module
            .long_id()
            .map(|li| li.idents().map(|t| id_text(&t).to_string()).collect())
            .unwrap_or_default();
        r.lexical.block_type_defs = HashSet::default();
        // An `[<AutoOpen>]` module declared in one `namespace N` block is
        // opened again by every later block of `N`, and only of `N`.
        // They enter this block at its start, outranking every declaration
        // of an earlier block.
        let block_start = u32::from(module.syntax().text_range().start());
        r.index.block_starts.push(block_start);
        let auto_open_type_shadow_names = block_auto_open_type_shadows
            .get(&block_key)
            .map(|shadows: &HashMap<String, state::AutoOpenTypeShadow>| {
                shadows
                    .iter()
                    .map(|(name, shadow)| {
                        let mut shadow = *shadow;
                        shadow.import_pos = shadow.import_pos.max(block_start);
                        (name.clone(), shadow)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut rec_module_names = HashSet::default();
        if module.is_rec() {
            collect_nested_module_names(module.decls(), &mut rec_module_names);
        }
        let prefix = module_prefix(&module);
        // The open state restarts at the implicit auto-opens, which are
        // namespace readings and so lend their `[<AutoOpen>]` modules as
        // shortening prefixes too (`Resolver::auto_open_shortening_prefixes`).
        r.scope = OpenScope::block_start(
            implicit_open_groups(r.assemblies),
            implicit_shortening_prefixes(r.assemblies),
            open_scope::BlockHeader {
                auto_open_type_shadow_names,
                rec_module_names,
                // A `module private Foo` root scopes its contents to the
                // module's parent (see [`OpenScope::access_floor`]); a
                // namespace / anonymous root is always public. The parent is
                // the header's path minus the module's own name.
                access_floor: (matches!(module.kind(), ModuleOrNamespaceKind::NamedModule)
                    && decls::header_is_private(module.syntax()))
                .then(|| block_key.len().saturating_sub(1)),
                in_exporting_module: prefix.is_some(),
                // A `module` header's own attributes: FCS checks them where a
                // later file names the module.
                attributed_module: prefix
                    .as_ref()
                    .filter(|_| decls::attributes_may_be_error_level(module.attributes()))
                    .map(|path| assemblies.names().intern_path(path)),
                recursive: module.is_rec(),
            },
        );
        // An anonymous top-level module roots its nested modules under the
        // implicit filename module (unmodeled), so they are not bare-cross-file
        // exportable; a `namespace`/`module` header (including `namespace
        // global`) is a real root. See [`Resolver::anonymous_root`].
        r.lexical.anonymous_root = matches!(module.kind(), ModuleOrNamespaceKind::Anon);
        if let Some(path) = &prefix {
            // A declared module shadows a same-named assembly type even with no
            // exports, so record it here, not from the exported values.
            r.index.module_paths.insert(assemblies.names(), path);
            let header_auto_open = attrs_auto_open(module.attributes());
            let header_private = decls::header_is_private(module.syntax());
            if header_auto_open && !r.lexical.anonymous_root {
                r.record_auto_open_module(path.clone(), header_private);
            }
            // The export-decl-list twin of the two lines above: one top-level
            // header decl carrying its `[<AutoOpen>]`/`private` bits, so
            // `module_headers` and `auto_open_module_paths` both derive (plan
            // Stage 2). A `NamedModule` is never the anonymous root, so this is
            // unconditionally exported.
            let header_pos = module_header_pos(&module);
            r.push_export_decl(
                DeclPath::new(assemblies.names(), path),
                header_pos,
                model::ExportDeclKind::Module {
                    header: true,
                    auto_open: header_auto_open,
                    private: header_private,
                },
            );
        }
        // The container prefix under which this header's nested modules are
        // qualified for *cross-file* reference — the header's `longId` for both
        // a `module` and a `namespace` (empty for an anonymous module /
        // `namespace global`). Unlike [`Resolver::module_path`] it is set for namespaces.
        r.lexical.container_path.set(
            module
                .long_id()
                .map(|li| li.idents().map(|t| id_text(&t).to_string()).collect())
                .unwrap_or_default(),
        );
        // Record the project namespaces this header declares — so a later (or
        // same-project) file's `open <namespace>` resolves relatively
        // ([`open_interpretations`](Resolver::open_interpretations)),
        // including the chained form `open Inner; open Deep`. F# namespaces are
        // hierarchical, so each ancestor prefix counts too:
        // - a `namespace Outer.Inner.Deep` header makes `Outer`, `Outer.Inner`, and
        //   `Outer.Inner.Deep` namespaces (`1..=len`);
        // - a *dotted top-level module* `module Outer.Inner.Helpers` makes the
        //   segments *before* the final module name — `Outer`, `Outer.Inner` —
        //   namespaces (`1..len`); the final segment is the module itself.
        let ns_upto = match module.kind() {
            ModuleOrNamespaceKind::DeclaredNamespace => r.lexical.container_path.len(),
            ModuleOrNamespaceKind::NamedModule => r.lexical.container_path.len().saturating_sub(1),
            ModuleOrNamespaceKind::Anon | ModuleOrNamespaceKind::GlobalNamespace => 0,
        };
        r.lexical.block_namespace_start = r.out.namespace_paths.len();
        r.lexical.block_container_len = r.lexical.container_path.len();
        for k in 1..=ns_upto {
            let ns = r.lexical.container_path[..k].to_vec();
            // The export-decl-list twin: one `Namespace` decl per ancestor prefix,
            // reproducing the `ns_upto` bound verbatim (plan pitfall 4).
            let decl_path = DeclPath::interned(r.lexical.container_path.prefix_id(k));
            r.out.namespace_paths.push(ns);
            r.push_export_decl(
                decl_path,
                module_header_pos(&module),
                model::ExportDeclKind::Namespace,
            );
        }
        // The enclosing-namespace depth of this block — the leading segments of
        // `container_path` that are namespaces. Constant as the walk descends into
        // nested modules (a nested module appends to `container_path` but not to the
        // namespace), so set once here at the top-level header.
        r.lexical.namespace_depth = ns_upto;
        // Activate this container's value frame for the block — merging same-named
        // `namespace` blocks (re-take the accumulated frame) and isolating distinct
        // ones (a fresh frame) — then store it back after. The nested-module
        // *shadow* set is container-scoped the same way: a distinct block must not
        // inherit a sibling's `module Sub` (it would veto a valid assembly
        // `Sub.…` there — FCS resolves it), while a same-named block must (its
        // `Sub.…` really is the project's — FCS).
        r.lexical.nested_module_locals = r
            .lexical
            .top_level_nested_locals
            .remove(&*r.lexical.container_path)
            .unwrap_or_default();
        r.lexical.augmentation_head_locals = r
            .lexical
            .top_level_augmentation_locals
            .remove(&*r.lexical.container_path)
            .unwrap_or_default();
        let frame = r
            .lexical
            .top_level
            .remove(&*r.lexical.container_path)
            .unwrap_or_default();
        r.lexical.module_frames.push(r.lexical.scopes.len());
        r.lexical.scopes.push(frame);
        // The block frame is now active: seed the implicit auto-opens'
        // `[<AutoOpen>]` modules (FSharp.Core's `Operators` /
        // `ExtraTopLevelOperators`) as source-ordered `opened` entries so bare
        // `printfn` / `id` / operators resolve. Like every open these are
        // `from_open` and dropped by the per-block leak guard below; nested
        // modules see them through the live scope stack.
        //
        // The implicitly opened namespaces' own union cases (`Some`, `None`,
        // `Ok`, …) fold around them: those with a definite target first, as
        // FCS folds a namespace's tycon tier before its auto-open modules, and
        // the opaque ones last, so a name whose order is unknown shadows rather
        // than loses ([`lookup::implicit_union_case_entries`]).
        //
        // All of it goes *below* what the frame already holds: a later
        // same-named `namespace N` block re-takes the bindings of the earlier
        // ones, which FCS adds after its implicit opens, so they must keep
        // winning over the seed.
        let seeded = fold_phase!(IMPLICIT_SEED_SPAN, {
            let retained = r.lexical.module_frame().len();
            let generation = r.scope.open_generation;
            let seed: Vec<state::ScopeEntry> =
                r.assemblies.implicit_seed().at(generation).collect();
            debug_assert_eq!(
                seed,
                state::implicit_seed_entries(r.assemblies, generation),
                "the env's memoised implicit seed differs from the per-block computation"
            );
            r.lexical.module_frame().extend(seed);
            let seeded = r.lexical.module_frame().len() - retained;
            r.lexical.module_frame().rotate_tail_right(0, seeded);
            seeded
        });
        fold_phase!(EARLIER_BLOCKS_SPAN, r.earlier_block_contributions(seeded));
        // …then what earlier files put in the root scope, and the block's
        // **own** enclosing namespace, which FCS opens implicitly as well
        // (`ImplicitlyOpenOwnNamespace`) — that is how a referenced assembly's
        // `[<AutoOpen>]` module in `namespace N` is in scope from a file that
        // declares `namespace N` and opens nothing. After the implicit
        // auto-opens, matching FCS's order: those are applied when the CCU is
        // added, before any block env exists.
        fold_phase!(BLOCK_START_SPAN, r.block_start_contributions(&module));
        // EX-3 §2(d): the block header's own attributes (`[<AutoOpen>] module
        // Test`) resolve in the block's opening scope — the implicit auto-opens
        // just seeded, no explicit `open` yet — which is FCS's env for them.
        r.resolve_attribute_lists(module.attributes());
        fold_phase!(DECLARATIONS_SPAN, {
            for decl in module.decls() {
                r.module_decl(&decl);
            }
        });
        if matches!(module.kind(), ModuleOrNamespaceKind::GlobalNamespace)
            && r.scope.latest_open_pos != 0
        {
            r.out.unknowables.raise(Unknowable::GlobalBlockOpen);
        }
        let mut frame = r
            .lexical
            .scopes
            .pop()
            .expect("container value frame is on the stack");
        r.lexical.module_frames.pop();
        // Opens are scoped to this one block: drop the entries an `open` brought
        // in ([`ScopeEntry::from_open`]) before storing the container frame back,
        // so a later same-named `namespace N` block re-takes only the value/case
        // *bindings* and not this block's imports (FCS-verified — opens do not
        // leak across same-named blocks, but namespace values merge). A *nested*
        // module's frame is popped and discarded, so its opened entries vanish
        // with no filter needed.
        frame.retain(|e| !e.from_open && e.mark.is_none());
        // The surviving bindings re-enter a later same-named block at that
        // block's generation zero: their stamps are THIS block's history, and
        // carrying them over would let a fresh block's counter (reset to 0)
        // misread them as stale. Semantically they precede everything the next
        // block declares, which is exactly generation 0.
        frame.set_generation(0);
        r.lexical
            .top_level
            .insert(r.lexical.container_path.to_vec(), frame);
        let locals = std::mem::take(&mut r.lexical.nested_module_locals);
        r.lexical
            .top_level_nested_locals
            .insert(r.lexical.container_path.to_vec(), locals);
        let augmentation_locals = std::mem::take(&mut r.lexical.augmentation_head_locals);
        r.lexical
            .top_level_augmentation_locals
            .insert(r.lexical.container_path.to_vec(), augmentation_locals);
        block_auto_open_type_shadows.insert(
            block_key,
            std::mem::take(&mut r.scope.auto_open_type_shadow_names),
        );
    }
    #[cfg(feature = "otel")]
    drop(_phase);
    #[cfg(feature = "otel")]
    let _phase = tracing::info_span!("resolve_finish").entered();
    let item_base = r.item_base;
    r.withhold_short_fsharp_opens(file.syntax());
    let mut rf = r
        .finish()
        .into_resolved_file(prescan, item_base, recovery, walk);
    rf.surface.extension_names = rf.syntactic_extension_names(file.syntax(), assemblies);
    rf.surface.damage = extension_names::damage(file.syntax(), recovery);
    rf.debug_assert_no_range_splits_a_glued_star(file.syntax());
    rf
}

/// One file in F# compilation order. A signature (`.fsi`) precedes the
/// implementation (`.fs`) it constrains, but other files can come between them.
/// See [`signature_partners`].
#[derive(Debug, Clone)]
pub enum SourceFile {
    /// An implementation file (`.fs`).
    Impl(ImplFile),
    /// A signature file (`.fsi`).
    Sig(SigFile),
}

impl SourceFile {
    /// Borrow the implementation tree, or return `None` for a signature.
    pub fn as_impl(&self) -> Option<&ImplFile> {
        match self {
            SourceFile::Impl(f) => Some(f),
            SourceFile::Sig(_) => None,
        }
    }

    /// Borrow the signature tree, or return `None` for an implementation.
    pub fn as_sig(&self) -> Option<&SigFile> {
        match self {
            SourceFile::Sig(f) => Some(f),
            SourceFile::Impl(_) => None,
        }
    }

    /// The root syntax node. Keeping the original tree for unchanged files lets
    /// incremental resolution reuse the result.
    pub fn syntax(&self) -> &SyntaxNode {
        match self {
            SourceFile::Impl(f) => f.syntax(),
            SourceFile::Sig(f) => f.syntax(),
        }
    }

    /// The dotted path of the file's single top-level `module` header, when
    /// the file is **module-headed** — exactly one fragment, of kind
    /// [`ModuleOrNamespaceKind::NamedModule`]. The AST-derived half of FCS's
    /// `QualifiedNameOfFile` (`QualFileNameOfImpls` / `QualFileNameOfSpecs`:
    /// a singleton module fragment names the file; an anonymous, namespace-
    /// headed, or multi-fragment file falls back to the filename). A leading
    /// `global` segment is stripped, as FCS's post-parse does.
    pub(crate) fn module_header_path(&self) -> Option<Vec<String>> {
        let fragments: Vec<ModuleOrNamespace> = match self {
            SourceFile::Impl(f) => f.modules().collect(),
            SourceFile::Sig(f) => f.modules().collect(),
        };
        match &fragments[..] {
            [only] if only.kind() == ModuleOrNamespaceKind::NamedModule => {
                header_long_id_path(only)
            }
            _ => None,
        }
    }

    /// Whether the file is **headerless** — its whole body lives in the
    /// implicit anonymous module (exactly one fragment, of kind
    /// [`ModuleOrNamespaceKind::Anon`]).
    fn is_headerless(&self) -> bool {
        let fragments: Vec<ModuleOrNamespace> = match self {
            SourceFile::Impl(f) => f.modules().collect(),
            SourceFile::Sig(f) => f.modules().collect(),
        };
        matches!(&fragments[..], [only] if only.kind() == ModuleOrNamespaceKind::Anon)
    }
}

/// The implicit anonymous-module path a headerless file's contents live
/// under: the QNOF's undeduplicated text, dots splitting into segments
/// (FCS's `ComputeAnonModuleName`). Empty for an impl-only wrapper's
/// placeholder QNOF.
fn implicit_module_path(qnof: &QualifiedNameOfFile) -> Vec<String> {
    qnof.undeduplicated_text()
        .split('.')
        .filter(|seg| !seg.is_empty())
        .map(str::to_string)
        .collect()
}

impl From<ImplFile> for SourceFile {
    fn from(file: ImplFile) -> Self {
        SourceFile::Impl(file)
    }
}

impl From<SigFile> for SourceFile {
    fn from(file: SigFile) -> Self {
        SourceFile::Sig(file)
    }
}

/// The dotted `idText` path of a top-level header's `LongIdent`, read past a
/// leading `global` marker ([`rooting::split_root`]; FCS's post-parse drops
/// the mangled global-namespace head). An escaped `` ``global`` `` head is a
/// genuine identifier and survives. `None` for a header with no (or an
/// empty) name, or a bare `global`, which names no module (FCS: FS0244; the
/// parser claims no such header).
fn header_long_id_path(fragment: &ModuleOrNamespace) -> Option<Vec<String>> {
    let li = fragment.long_id()?;
    let idents: Vec<SyntaxToken> = li.idents().collect();
    let (_, read) = rooting::split_root(&idents).ok()?;
    let segments: Vec<String> = read.iter().map(|t| id_text(t).to_string()).collect();
    (!segments.is_empty()).then_some(segments)
}

/// A parsed file, its name for pairing signatures with implementations, and the
/// recovery information from its parse. Supply one entry per file in
/// compilation order, including signatures.
#[derive(Debug, Clone)]
pub struct ProjectFile {
    /// The implementation or signature tree.
    pub file: SourceFile,
    /// This file's entry in [`crate::qualified_names`].
    pub qnof: QualifiedNameOfFile,
    /// Use [`SyntaxRecovery::of`] while you still have the parse result. With
    /// [`SyntaxRecovery::Unretained`], inference can't trust the file's
    /// annotations.
    pub recovery: SyntaxRecovery,
}

impl ProjectFile {
    /// Combine a tree, its entry from [`crate::qualified_names`] and recovery
    /// information from the same parse.
    pub fn new(file: SourceFile, qnof: QualifiedNameOfFile, recovery: SyntaxRecovery) -> Self {
        ProjectFile {
            file,
            qnof,
            recovery,
        }
    }

    /// Wrap an implementation file for an impl-only fold. Pairing starts at a
    /// signature, so with no `.fsi` in the input the QNOF is never consulted
    /// and a placeholder suffices.
    fn impl_only(file: ImplFile) -> Self {
        ProjectFile {
            file: SourceFile::Impl(file),
            qnof: QualifiedNameOfFile::placeholder(),
            // The bare-`ImplFile` entry points take trees without the parses
            // that produced them, so nothing here can prove a clean parse. The
            // cost is inference declining every declaration in the fold; a
            // caller that wants types must go through
            // [`resolve_project_files`] with a real [`SyntaxRecovery`].
            recovery: SyntaxRecovery::Unretained,
        }
    }
}

/// Wrap an impl-only Compile list for the general fold (syntax-handle clones are
/// reference-counted handles, so this is cheap).
fn impl_only_files(files: &[ImplFile]) -> Vec<ProjectFile> {
    files.iter().cloned().map(ProjectFile::impl_only).collect()
}

/// Pair signatures with implementations. The result has one entry per file. A
/// pair points to each other by index, and an unpaired file gets `None`.
///
/// A signature applies to the first following implementation with the same
/// [`QualifiedNameOfFile`]. For example, given `A.fsi`, `B.fs` and `A.fs` with
/// matching names for the two `A` files, the result is `[Some(2), None,
/// Some(0)]`.
///
/// If another signature with the same name appears before the implementation,
/// the later one wins. Duplicate signatures or implementations can be compiler
/// errors. This function only reports how the resolver pairs them.
pub fn signature_partners(files: &[ProjectFile]) -> Vec<Option<usize>> {
    let mut pending: HashMap<&str, usize> = HashMap::default();
    let mut partner = vec![None; files.len()];
    for (i, pf) in files.iter().enumerate() {
        match &pf.file {
            SourceFile::Sig(_) => {
                pending.insert(pf.qnof.text(), i);
            }
            SourceFile::Impl(_) => {
                if let Some(sig) = pending.remove(pf.qnof.text()) {
                    partner[i] = Some(sig);
                    partner[sig] = Some(i);
                }
            }
        }
    }
    partner
}

/// A `.fsi` file's whole contribution to the fold
/// (`docs/fsi-signature-restriction-plan.md`): its screen, and (Stage 2) the
/// arena + stashed export list of its **exactly-modelled surviving surface**
/// — plain public `val`s and visible union/enum cases directly under a
/// module root — which the paired implementation's slot materialises.
struct SignatureSurface {
    screen: Arc<model::SigScreen>,
    defs: DefArena,
    exports: Vec<model::SigExport>,
}

/// Whether the node carries any accessibility token (`private` / `internal` /
/// `public`) anywhere. Gates the *type* surface: `type private T` and
/// repr-level accessibility (`type T = private | …`) are a later Stage-3
/// slice — a skipped decl's names stay in the screen's token set, so
/// readings of them defer.
fn has_access_token(node: &SyntaxNode) -> bool {
    use borzoi_cst::syntax::SyntaxKind;
    node.tokens_where(|k| k == SyntaxKind::ACCESS_TOK)
        .next()
        .is_some()
}

/// The accessibility classification of one signature `val` (FCS-probed
/// 2026-07-18; `docs/fsi-signature-restriction-plan.md` Stage 3).
enum SigValAccess {
    /// No modifier, `public`, or `internal`: all project-visible — one
    /// project is one assembly, so `internal` restricts nothing sema can
    /// see — and a cross-file use binds the `.fsi` ident, clean. The val
    /// exports exactly like a plain public one.
    Exported,
    /// `private`: the val exports with a **restricted access root** (its
    /// declaring container — [`ExportedItem::access_root_len`](model::ExportedItem)
    /// semantics, exactly as an impl-side `let private`). FCS-probed both
    /// ways: a later fragment of the *same module* reads it
    /// diagnostics-clean (the `.fsi` ident is the decl — codex Stage-3
    /// round 1), while everywhere else it behaves as dropped — an earlier
    /// public fragment's same-path value or a colliding assembly member
    /// binds *cleanly*, and a direct outside reading is FS1094 (never
    /// clean). The shared accessibility machinery
    /// ([`accessible_from`](model::accessible_from) through
    /// `latest_accessible_value`) delivers all three verdicts per site.
    Private,
    /// An access-token shape we cannot place (more than one token, or one
    /// that does not precede the ident). Skip the decl; its names stay
    /// screened.
    Unknown,
}

/// Classify a signature `val`'s accessibility from its head — the one
/// `ACCESS_TOK` slot before the ident (`val mutable inline private x : T`).
fn sig_val_access(vd_node: &SyntaxNode, ident: &SyntaxToken) -> SigValAccess {
    use borzoi_cst::syntax::SyntaxKind;
    let mut toks = vd_node.tokens_where(|k| k == SyntaxKind::ACCESS_TOK);
    let Some(tok) = toks.next() else {
        return SigValAccess::Exported;
    };
    if toks.next().is_some() || tok.fcs_range().start() >= ident.fcs_range().start() {
        return SigValAccess::Unknown;
    }
    match tok.text() {
        "private" => SigValAccess::Private,
        "internal" | "public" => SigValAccess::Exported,
        _ => SigValAccess::Unknown,
    }
}

/// Whether a `val`'s declared type makes it a **function** (`int -> int`):
/// a top-level arrow, looked through a `when …` constraint wrapper
/// (`'T -> 'T when 'T : comparison` is `Type::Constrained` over the arrow —
/// FCS still classifies the val as a function). A *parenthesised* arrow is
/// NOT looked through: `val f : (int -> int)` is a value of function type
/// (FCS's arity distinction — no curried args), matching the impl-side
/// `let f = fun …` classification.
fn sig_val_type_is_function(ty: Option<Type>) -> bool {
    match ty {
        Some(Type::Fun(_)) => true,
        Some(Type::Constrained(c)) => sig_val_type_is_function(c.base()),
        _ => false,
    }
}

/// Collect the exactly-modelled exports of one signature container (a module
/// root's direct `sig_decls`): `val`s of every accessibility (active-pattern
/// and operator-named `val`s are Stage 3 — a `val` with no plain ident is
/// skipped; a `val private` exports with its container as access root, see
/// [`SigValAccess::Private`]) and the cases of visible union/enum
/// representations. Everything skipped stays covered by the screen's
/// over-approximated name set, so it defers rather than falling through.
///
/// `access_floor` is the container's own accessibility: `Some(k)` for a
/// `module private` header (its **parent** prefix length — the impl-side
/// floor rule, see `decls::export_access_root_len`; FCS-probed: a private
/// module's surface is visible to the whole enclosing container, e.g. any
/// same-namespace sibling in any file, clean), `None` for a public /
/// `internal` header. Every export inherits the floor; a `val private`
/// deepens it to its own container.
/// Record every container **at or under** `container` whose signature
/// declares an `[<AutoOpen>]` type.
///
/// Recursive because an `open` publishes the module's own names *and* those
/// of its `[<AutoOpen>]` descendants: a borrowed name can therefore arrive
/// from any depth, and the marker must name the container it actually sits
/// in so that both `open` of that container and `open` of any ancestor see
/// it (`ProjectItems::opaque_hidden_value_module` matches on the subtree).
fn collect_auto_open_type_containers(
    container: &[String],
    decls: &[SigDecl],
    out: &mut Vec<Vec<String>>,
) {
    collect_auto_open_type_containers_under(&mut container.to_vec(), decls, out);
}

/// [`collect_auto_open_type_containers`] with the container path as one
/// buffer, a nested module's segments pushed for its subtree and popped after:
/// a path copied per level is quadratic in the nesting depth.
fn collect_auto_open_type_containers_under(
    container: &mut Vec<String>,
    decls: &[SigDecl],
    out: &mut Vec<Vec<String>>,
) {
    for decl in decls {
        match decl {
            SigDecl::Types(types) => {
                // Before any of the export walker's `continue`s: a type it
                // skips (an accessibility modifier, a dotted name) still
                // publishes members if it is auto-open.
                if types.defns().any(|defn| sig_type_may_be_auto_open(&defn)) {
                    out.push(container.to_vec());
                }
            }
            // An exception is a type too, and may carry static members.
            SigDecl::Exception(exn) => {
                if may_publish_statics(exn.attributes(), exn.syntax(), false) {
                    out.push(container.to_vec());
                }
            }
            SigDecl::NestedModule(nm) => {
                let Some(li) = nm.long_id() else { continue };
                let depth = container.len();
                container.extend(li.idents().map(|t| id_text(&t).to_string()));
                collect_auto_open_type_containers_under(
                    container,
                    &nm.sig_decls().collect::<Vec<_>>(),
                    out,
                );
                container.truncate(depth);
            }
            _ => {}
        }
    }
}

/// Whether a signature type may be `[<AutoOpen>]` and publish static members
/// where its container is opened: spelled so, or carrying any attribute at all
/// (an abbreviation can rename `AutoOpenAttribute`) while having statics to
/// publish — a `static` member in its signature, or an abbreviation's
/// borrowed ones. A type whose signature declares no static member publishes
/// none, auto-open or not.
fn sig_type_may_be_auto_open(defn: &TypeDefn) -> bool {
    may_publish_statics(
        defn.attributes(),
        defn.syntax(),
        matches!(defn.repr(), Some(TypeDefnRepr::Abbrev(_))),
    )
}

/// [`sig_type_may_be_auto_open`] over any type-like declaration — a `type`
/// definition or an `exception` — given its attribute lists, its syntax (for
/// a `static` member) and whether it is an abbreviation (whose statics are
/// borrowed from its target).
fn may_publish_statics(
    attrs: impl Iterator<Item = AttributeList>,
    syntax: &SyntaxNode,
    abbreviation: bool,
) -> bool {
    let attrs: Vec<AttributeList> = attrs.collect();
    if attrs_auto_open(attrs.iter().cloned()) {
        return true;
    }
    !attrs.is_empty()
        && (abbreviation
            || syntax
                .tokens_where(|k| k == SyntaxKind::STATIC_TOK)
                .next()
                .is_some())
}

/// Whether a signature type's cases are **certainly** in bare scope where
/// its container is opened: it carries no attribute at all.
///
/// An attribute is known only by its written name, and any name can be an
/// abbreviation of `RequireQualifiedAccessAttribute` (`type Obsolete =
/// RequireQualifiedAccessAttribute`, then `[<Obsolete>]`), just as
/// `[<RequireQualifiedAccess>]` can name something else. So an attributed
/// type's cases are exported type-qualified only, and their bare names are
/// shadowed without a target
/// ([`SigScreen::namespace_unexported_names`](model::SigScreen::namespace_unexported_names)).
fn sig_cases_certainly_bare(defn: &TypeDefn) -> bool {
    defn.attributes().next().is_none()
}

/// The names a signature type definition may put in **bare value scope**:
/// every union case (whether the type is `[<RequireQualifiedAccess>]` is not
/// knowable from its written attributes), every enum case, and a single-ident
/// abbreviation target (FCS reads one that names no type as a nullary union
/// case). Over-collected where uncertain.
fn sig_bare_value_idents(defn: &TypeDefn) -> Vec<SyntaxToken> {
    match defn.repr() {
        Some(TypeDefnRepr::Union(u)) => u.cases().filter_map(|c| c.ident()).collect(),
        Some(TypeDefnRepr::Enum(e)) => e.cases().filter_map(|c| c.ident()).collect(),
        Some(TypeDefnRepr::Abbrev(a)) => a
            .ty()
            .as_ref()
            .and_then(abbrev_target_single_ident)
            .into_iter()
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether the definition declares a case [`sig_bare_value_idents`] cannot
/// name: an operator-named union case (`([])`, `(::)`, whose names are
/// `op_Nil` / `op_ColonColon`), or one the parse left without an ident. Such
/// a case is a bare name the fold cannot list.
fn sig_has_unnamed_case(defn: &TypeDefn) -> bool {
    match defn.repr() {
        Some(TypeDefnRepr::Union(u)) => u.cases().any(|c| c.ident().is_none()),
        Some(TypeDefnRepr::Enum(e)) => e.cases().any(|c| c.ident().is_none()),
        _ => false,
    }
}

/// The type's own name, when the type may take FCS's unqualified
/// **constructor slot** and so compete with a same-named case: anything but
/// an attribute-free union or record — a class, an abbreviation, an opaque
/// `type T` whose representation the signature hides, a type an attribute
/// may make a struct.
fn sig_type_slot_name(defn: &TypeDefn) -> Option<SyntaxToken> {
    let plain = matches!(
        defn.repr(),
        Some(TypeDefnRepr::Union(_) | TypeDefnRepr::Record(_))
    ) && defn.attributes().next().is_none();
    if plain {
        return None;
    }
    defn.long_id().and_then(single_ident)
}

/// The bare value names more than one of `decls` puts in scope: plain
/// `val`s, the cases of a union without `[<RequireQualifiedAccess>]`, enum
/// cases, a single-ident abbreviation target (FCS reads one that names no
/// type as a nullary union case), and exception constructors. Counted
/// syntactically, modelled or not, since a declaration the export walk skips
/// still occupies its name.
fn contested_bare_value_names(decls: &[SigDecl]) -> HashSet<String> {
    let mut seen: HashSet<String> = HashSet::default();
    let mut contested: HashSet<String> = HashSet::default();
    let mut note = |name: String| {
        if !seen.insert(name.clone()) {
            contested.insert(name);
        }
    };
    for decl in decls {
        match decl {
            SigDecl::Val(vd) => {
                if let Some(ident) = vd
                    .val_sig()
                    .filter(|vs| vs.active_pat_name().is_none())
                    .and_then(|vs| vs.ident())
                {
                    note(id_text(&ident).to_string());
                }
            }
            SigDecl::Types(types) => {
                for defn in types.defns() {
                    for ident in sig_bare_value_idents(&defn)
                        .into_iter()
                        .chain(sig_type_slot_name(&defn))
                    {
                        note(id_text(&ident).to_string());
                    }
                }
            }
            SigDecl::Exception(exn) => {
                if let Some(ident) = exn.union_case().and_then(|c| c.ident()) {
                    note(id_text(&ident).to_string());
                }
            }
            _ => {}
        }
    }
    contested
}

fn collect_sig_container_exports(
    names: &NameTable,
    container: &[String],
    decls: impl Iterator<Item = SigDecl>,
    access_floor: Option<usize>,
    defs: &mut DefArena,
    exports: &mut Vec<model::SigExport>,
    auto_open_type_containers: &mut Vec<Vec<String>>,
) {
    let decls: Vec<SigDecl> = decls.collect();
    // Every container shape — a named `module M.N` header, a namespace-direct
    // `module N`, a headerless file's implicit filename module — reaches its
    // decls through this one function, so scanning here is what keeps a shape
    // from being forgotten ([`model::SigScreen::auto_open_type_containers`]).
    collect_auto_open_type_containers(container, &decls, auto_open_type_containers);
    // A bare name two of the container's declarations both put in value
    // scope gets no bare identity: which one FCS binds turns on declaration
    // order and kind, and one of them may be a declaration this walk does not
    // model at all (an abbreviation FCS reads as a nullary case, a privately
    // represented union, an exception). Its type-qualified paths are
    // unaffected — `A.Ok` and `B.Ok` are distinct.
    let contested = contested_bare_value_names(&decls);
    // A type name two definitions share (`type U` beside `type U<'a>`) keys
    // both types' cases at one type-qualified path, which FCS tells apart by
    // arity: neither type's cases export type-qualified.
    let contested_types: HashSet<String> = {
        let mut seen = HashSet::default();
        decls
            .iter()
            .filter_map(|decl| match decl {
                SigDecl::Types(types) => Some(types.defns()),
                _ => None,
            })
            .flatten()
            .filter_map(|defn| defn.long_id().and_then(single_ident))
            .map(|ident| id_text(&ident).to_string())
            .filter(|name| !seen.insert(name.clone()))
            .collect()
    };
    let decls = decls.into_iter();
    debug_assert!(
        access_floor.is_none_or(|f| f < container.len()),
        "access_floor must be a proper prefix length of the container"
    );
    let container_id = names.intern_path(container);
    let mut push = |defs: &mut DefArena,
                    def: Def,
                    qualified: bool,
                    access_root_len: Option<usize>,
                    case: Option<CaseKind>,
                    type_qualified: Option<DeclPath>,
                    attributed: bool,
                    case_attributes: model::CaseAttributes| {
        let name = def.name();
        let text = names.text(name);
        let pos = def.range.start();
        // A signature has no expressions: every ident it binds is a
        // declaration.
        let def_id = defs.push(DefSpace::Declaration, def);
        let qualified = qualified && !contested.contains(text);
        exports.push(model::SigExport {
            name: ExportName::new(name),
            qualified,
            path: DeclPath::under(names, container_id, &[text]),
            def: def_id,
            access_root_len,
            case,
            type_qualified,
            attributed,
            case_attributes,
            under_attributed_module: false,
            pos,
        });
    };
    for decl in decls {
        match decl {
            SigDecl::Val(vd) => {
                let Some(vs) = vd.val_sig() else { continue };
                // Active-pattern / operator-named `val`s are Stage 3,
                // whatever their accessibility: their case names stay
                // screened.
                if vs.active_pat_name().is_some() {
                    continue;
                }
                let Some(ident) = vs.ident() else { continue };
                let access_root_len = match sig_val_access(vd.syntax(), &ident) {
                    SigValAccess::Exported => access_floor,
                    // Own-container `private` is always the deeper boundary
                    // (the floor is a proper prefix of the container).
                    SigValAccess::Private => Some(container.len()),
                    SigValAccess::Unknown => continue,
                };
                // Any attribute list is a maybe-`[<Literal>]`
                // (`ExportedItem::attributed` — presence is the sound
                // over-approximation).
                let attributed = vd.attributes().next().is_some();
                let is_function = sig_val_type_is_function(vs.ty());
                let def = Def::from_token(names, &ident, DefKind::Value { is_function });
                push(
                    defs,
                    def,
                    true,
                    access_root_len,
                    None,
                    None,
                    attributed,
                    model::CaseAttributes::default(),
                );
            }
            SigDecl::Types(types) => {
                for defn in types.defns() {
                    // Accessibility on the type or its representation
                    // (`type private T`, `type T = private | …`) is Stage 3:
                    // skip — the screen keeps the cases deferred.
                    if has_access_token(defn.syntax()) {
                        continue;
                    }
                    let Some(type_ident) = defn.long_id().and_then(single_ident) else {
                        continue;
                    };
                    let type_name = id_text(&type_ident).to_string();
                    // A case enters bare scope only when the type is
                    // certainly not `[<RequireQualifiedAccess>]`; otherwise
                    // it exports type-qualified only.
                    let rqa = !sig_cases_certainly_bare(&defn);
                    let type_contested = contested_types.contains(&type_name);
                    let on_type = decls::attributes_may_be_error_level(defn.attributes());
                    let tq_path = |case: &str| {
                        (!type_contested)
                            .then(|| DeclPath::under(names, container_id, &[&*type_name, case]))
                    };
                    match defn.repr() {
                        Some(TypeDefnRepr::Union(u)) => {
                            let case_attributes = model::CaseAttributes {
                                on_type,
                                on_cases: u
                                    .cases()
                                    .any(|c| decls::attributes_may_be_error_level(c.attributes())),
                            };
                            for case in u.cases() {
                                // Operator-named cases (`([])` / `(::)`) are
                                // Stage 3.
                                let Some(ident) = case.ident() else { continue };
                                let def = Def::from_token(names, &ident, DefKind::UnionCase);
                                let tq = tq_path(names.text(def.name()));
                                push(
                                    defs,
                                    def,
                                    // An RQA union case is not in the value
                                    // namespace — type-qualified only.
                                    !rqa,
                                    access_floor,
                                    Some(CaseKind::Union {
                                        require_qualified: rqa,
                                    }),
                                    tq,
                                    false,
                                    case_attributes,
                                );
                            }
                        }
                        Some(TypeDefnRepr::Enum(e)) => {
                            for case in e.cases() {
                                let Some(ident) = case.ident() else { continue };
                                let def = Def::from_token(names, &ident, DefKind::EnumCase);
                                let tq = tq_path(names.text(def.name()));
                                push(
                                    defs,
                                    def,
                                    false,
                                    access_floor,
                                    Some(CaseKind::Enum),
                                    tq,
                                    false,
                                    model::CaseAttributes {
                                        on_type,
                                        on_cases: false,
                                    },
                                );
                            }
                        }
                        // Opaque (no repr), abbreviation, record, object
                        // model, …: no case identity — opacity hides members
                        // (the crux), and the richer decl kinds are Stage 3.
                        _ => {}
                    }
                }
            }
            // Exceptions, nested modules, abbreviations: Stage 3. Their
            // names stay screened.
            _ => {}
        }
    }
}

/// Mark `exports`, a signature module's direct surface, as under a module
/// that may carry an error-level attribute
/// ([`model::ExportedItem::under_attributed_module`]) when its header's
/// `attributes` may: a later file sees the module's attributes as its
/// signature declares them.
fn mark_under_attributed_module(
    exports: &mut [model::SigExport],
    attributes: impl Iterator<Item = borzoi_cst::syntax::AttributeList>,
) {
    if decls::attributes_may_be_error_level(attributes) {
        for export in exports {
            export.under_attributed_module = true;
        }
    }
}

/// A `.fsi` file's fold contribution — the screen (see
/// [`SigScreen`](model::SigScreen): the module roots it constrains, the
/// signature's `[<AutoOpen>]` verdicts (authoritative — conclusion 6), and
/// the over-approximated name set of every non-trivia token's `idText` plus
/// its ident-shaped pieces, so a name inside a composite token — an
/// active-pattern `(|Even|Odd|)` — is covered however the lexer tokenises
/// it; over-approximation only ever defers) — plus the Stage-2 export
/// surface ([`collect_sig_container_exports`]) whose exact paths are the
/// screen's exemption set.
fn signature_surface(
    sig: &SigFile,
    qnof: &QualifiedNameOfFile,
    names: &NameTable,
) -> SignatureSurface {
    let mut roots = Vec::new();
    let mut auto_open_nested = Vec::new();
    let mut auto_open_type_containers = Vec::new();
    let mut value_paths = Vec::new();
    let mut bare_value_paths: Vec<Vec<String>> = Vec::new();
    let mut namespaces: HashSet<Vec<String>> = HashSet::default();
    let mut namespace_slot_type_names: Vec<(Vec<String>, String)> = Vec::new();
    let mut defs = DefArena::default();
    let mut exports = Vec::new();
    for fragment in sig.modules() {
        match fragment.kind() {
            ModuleOrNamespaceKind::NamedModule => {
                if let Some(path) = header_long_id_path(&fragment) {
                    // A `module internal M` header restricts nothing sema
                    // can see (one project = one assembly; FCS-probed).
                    // `module private M` exports with its **parent** as the
                    // access floor (FCS-probed: a same-namespace sibling in
                    // any file reads the surface clean, decl = the `.fsi`;
                    // outside it only FS1092/FS1094 — the site-aware lookup
                    // delivers both verdicts).
                    let access_floor =
                        decls::header_is_private(fragment.syntax()).then(|| path.len() - 1);
                    let first = exports.len();
                    collect_sig_container_exports(
                        names,
                        &path,
                        fragment.sig_decls(),
                        access_floor,
                        &mut defs,
                        &mut exports,
                        &mut auto_open_type_containers,
                    );
                    mark_under_attributed_module(&mut exports[first..], fragment.attributes());
                    roots.push(model::SigRoot {
                        path,
                        auto_open: attrs_auto_open(fragment.attributes()),
                        implicit: false,
                    });
                }
            }
            ModuleOrNamespaceKind::DeclaredNamespace | ModuleOrNamespaceKind::GlobalNamespace => {
                let ns: Vec<String> = fragment
                    .long_id()
                    .map(|li| li.idents().map(|t| id_text(&t).to_string()).collect())
                    .unwrap_or_default();
                namespaces.insert(ns.clone());
                for decl in fragment.sig_decls() {
                    match decl {
                        SigDecl::NestedModule(nm) => {
                            let Some(li) = nm.long_id() else { continue };
                            let mut path = ns.clone();
                            path.extend(li.idents().map(|t| id_text(&t).to_string()));
                            // A namespace-direct module is the module *root*
                            // (nesting deeper is Stage 3): collect its direct
                            // surface — `module internal` included (project-
                            // visible, FCS-probed), `module private` with the
                            // enclosing namespace as its access floor
                            // (FCS-probed: sibling-visible, outside-erroring).
                            let access_floor =
                                decls::header_is_private(nm.syntax()).then(|| path.len() - 1);
                            let first = exports.len();
                            collect_sig_container_exports(
                                names,
                                &path,
                                nm.sig_decls(),
                                access_floor,
                                &mut defs,
                                &mut exports,
                                &mut auto_open_type_containers,
                            );
                            mark_under_attributed_module(&mut exports[first..], nm.attributes());
                            let auto_open = attrs_auto_open(nm.attributes());
                            if auto_open {
                                auto_open_nested.push(path.clone());
                            }
                            roots.push(model::SigRoot {
                                path,
                                auto_open,
                                implicit: false,
                            });
                        }
                        // Value-namespace members declared *directly under
                        // the namespace* — union/enum case names and
                        // exception constructors (a `val` cannot sit there).
                        // These live outside every module root, so they get
                        // their own exposed value paths (RQA-blind: an
                        // over-collected RQA case only defers more).
                        SigDecl::Types(types) => {
                            // No case here gets an identity: each bare name
                            // the type may put in scope where `ns` is opened
                            // shadows by name instead
                            // ([`model::SigScreen::namespace_unexported_names`]).
                            // A type directly under the namespace has no
                            // container walker to report an `[<AutoOpen>]`
                            // on it: the namespace itself is the container.
                            collect_auto_open_type_containers(
                                &ns,
                                &[SigDecl::Types(types.clone())],
                                &mut auto_open_type_containers,
                            );
                            // A case the scan cannot name is a name the fold
                            // cannot list: the namespace hides behind the
                            // barrier, as an `[<AutoOpen>]` type's does.
                            if types.defns().any(|defn| sig_has_unnamed_case(&defn)) {
                                auto_open_type_containers.push(ns.clone());
                            }
                            for defn in types.defns() {
                                if let Some(ident) = sig_type_slot_name(&defn) {
                                    namespace_slot_type_names
                                        .push((ns.clone(), id_text(&ident).to_string()));
                                }
                                for ident in sig_bare_value_idents(&defn) {
                                    let mut path = ns.clone();
                                    path.push(id_text(&ident).to_string());
                                    bare_value_paths.push(path);
                                }
                                let case_idents: Vec<SyntaxToken> = match defn.repr() {
                                    Some(TypeDefnRepr::Union(u)) => {
                                        u.cases().filter_map(|c| c.ident()).collect()
                                    }
                                    Some(TypeDefnRepr::Enum(e)) => {
                                        e.cases().filter_map(|c| c.ident()).collect()
                                    }
                                    // `type Color = Shared` parses as an
                                    // abbreviation, but FCS reads a
                                    // single-ident target that names no type
                                    // as a nullary union case
                                    // (`TyconCoreAbbrevThatIsReallyAUnion`).
                                    // Over-approximate: treat any
                                    // single-ident target as possibly a
                                    // case (a genuine abbreviation target
                                    // only defers more).
                                    Some(TypeDefnRepr::Abbrev(a)) => a
                                        .ty()
                                        .as_ref()
                                        .and_then(abbrev_target_single_ident)
                                        .into_iter()
                                        .collect(),
                                    _ => Vec::new(),
                                };
                                for ident in case_idents {
                                    let mut path = ns.clone();
                                    path.push(id_text(&ident).to_string());
                                    value_paths.push(path);
                                }
                            }
                        }
                        SigDecl::Exception(exn) => {
                            collect_auto_open_type_containers(
                                &ns,
                                &[SigDecl::Exception(exn.clone())],
                                &mut auto_open_type_containers,
                            );
                            match exn.union_case().and_then(|c| c.ident()) {
                                Some(ident) => {
                                    let mut path = ns.clone();
                                    path.push(id_text(&ident).to_string());
                                    bare_value_paths.push(path.clone());
                                    value_paths.push(path);
                                }
                                None => auto_open_type_containers.push(ns.clone()),
                            }
                        }
                        // A `val` cannot sit directly under a namespace (FCS
                        // rejects it); if one parses, nothing here lists
                        // the name it would bring, so the namespace is
                        // treated as publishing names it cannot list.
                        SigDecl::Val(_) => auto_open_type_containers.push(ns.clone()),
                        // An `open`, a directive, and a module abbreviation
                        // (file-local) put nothing in the namespace.
                        SigDecl::Open(_) | SigDecl::HashDirective(_) | SigDecl::ModuleAbbrev(_) => {
                        }
                    }
                }
            }
            ModuleOrNamespaceKind::Anon => {
                // A headerless signature restricts the **implicit filename
                // module** (FCS's `ComputeAnonModuleName`: the canonicalised
                // stem, dots splitting into path segments — which the QNOF
                // carries, dedup suffix stripped). Without this root a
                // paired headerless `A.fsi` would screen nothing and a
                // sig-exposed name could commit to a colliding assembly
                // member (codex round 3).
                let path: Vec<String> = qnof
                    .undeduplicated_text()
                    .split('.')
                    .filter(|seg| !seg.is_empty())
                    .map(str::to_string)
                    .collect();
                if !path.is_empty() {
                    // The implicit module is the container of the
                    // headerless signature's decls, so its Stage-2 surface
                    // collects under it — addressable cross-file even
                    // though the unsigned headerless impl's own values are
                    // not.
                    collect_sig_container_exports(
                        names,
                        &path,
                        fragment.sig_decls(),
                        None,
                        &mut defs,
                        &mut exports,
                        &mut auto_open_type_containers,
                    );
                    roots.push(model::SigRoot {
                        path,
                        auto_open: false,
                        implicit: true,
                    });
                }
            }
        }
    }
    // The screen's exemption sets: exactly the paths the collected surface
    // carries an identity for, split by namespace (the case half exempts
    // only the type-qualified case lookups — see
    // [`SigScreen::exported_case_paths`](model::SigScreen)).
    let exported_value_paths: HashSet<Vec<String>> = exports
        .iter()
        .filter(|e| e.qualified)
        .map(|e| e.path.spell(names))
        .collect();
    let exported_case_paths: HashSet<Vec<String>> = exports
        .iter()
        .filter_map(|e| e.type_qualified.as_ref().map(|p| p.spell(names)))
        .collect();
    // The bare names the signature may expose directly under a namespace
    // without an exported identity: in scope, shadowing, naming nothing.
    let namespace_unexported_names: Vec<(Vec<String>, String)> = bare_value_paths
        .iter()
        .filter(|path| !exported_value_paths.contains(*path))
        .filter_map(|path| {
            let (name, container) = path.split_last()?;
            Some((container.to_vec(), name.clone()))
        })
        .collect();
    // Every attribute spelling the signature writes, as written: the trust
    // rule expands each to the names FCS may look it up under.
    let attribute_spellings: HashSet<String> =
        contributors::attribute_spellings(sig.syntax().descendants_of::<AttributeList>())
            .into_iter()
            .collect();
    let screen = Arc::new(model::SigScreen {
        roots,
        names: sig_token_names(sig),
        auto_open_nested,
        auto_open_type_containers,
        value_paths,
        exported_value_paths,
        exported_case_paths,
        namespaces,
        namespace_slot_type_names,
        namespace_unexported_names,
        attribute_spellings,
    });
    SignatureSurface {
        screen,
        defs,
        exports,
    }
}

/// The signature's over-approximated exposable-name set: any name a `.fsi`
/// can expose (a `val`, a union case, a record field, an exception, an
/// active-pattern case name, …) necessarily appears in its token stream, so
/// collecting every non-trivia token's `idText` — plus each token's
/// ident-shaped pieces — is a sound over-approximation. Trivia (whitespace,
/// comments, directives, inactive code) is excluded: a name mentioned only in
/// a comment must not screen.
fn sig_token_names(sig: &SigFile) -> HashSet<String> {
    let mut names = HashSet::default();
    for token in sig
        .syntax()
        .descendants_with_tokens()
        .filter_map(|el| el.into_token())
    {
        if token.kind().is_trivia() {
            continue;
        }
        let text = &*id_text(&token);
        names.insert(text.to_string());
        for piece in text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '\'')) {
            if !piece.is_empty() && piece != text {
                names.insert(piece.to_string());
            }
        }
    }
    names
}

/// Resolve a list of implementation files in compilation order. A file can use
/// declarations from earlier files.
///
/// For signatures or type inference use [`resolve_project_files`] instead. This
/// convenience function has no parser diagnostics, so it marks recovery
/// information as [`SyntaxRecovery::Unretained`] for every file.
pub fn resolve_project(files: &[ImplFile], assemblies: &AssemblyEnv) -> ResolvedProject {
    resolve_project_files_impl(&impl_only_files(files), files.len(), assemblies, None)
}

/// Resolve names throughout a project. Supply the complete file list in
/// compilation order, including signatures. Use [`crate::qualified_names`] to
/// give each file its name.
///
/// For example, if `Totals.fsi` declares `sum` and `Totals.fs` also defines a
/// private helper, a later file can refer to `Totals.sum`. The resolver can
/// point that reference at the signature declaration. The helper stays hidden.
///
/// # Example
///
/// Suppose `Orders.fs` uses `Products.price` from `Products.fs`. Look up the
/// reference in the second file and follow it to its definition in the first.
///
/// ```
/// use borzoi_cst::parser::parse;
/// use borzoi_cst::syntax::{AstNode, ImplFile};
/// use borzoi_sema::{
///     AssemblyEnv, ProjectFile, SourceFile, SyntaxRecovery, qualified_names,
///     resolve_project_files,
/// };
///
/// let products = parse("module Products\nlet price = 12\n");
/// let orders = parse("module Orders\nlet total = Products.price\n");
/// let sources = [
///     SourceFile::Impl(ImplFile::cast(products.root.clone()).unwrap()),
///     SourceFile::Impl(ImplFile::cast(orders.root.clone()).unwrap()),
/// ];
/// let paths = ["/shop/Products.fs".into(), "/shop/Orders.fs".into()];
/// let names = qualified_names(&sources, &paths);
/// let files: Vec<_> = sources.into_iter()
///     .zip(names)
///     .zip([&products, &orders])
///     .map(|((file, name), parsed)| ProjectFile::new(file, name, SyntaxRecovery::of(parsed)))
///     .collect();
///
/// let env = AssemblyEnv::default();
/// let project = resolve_project_files(&files, &env);
/// let (index, def) = project.file(1).resolutions().values()
///     .filter_map(|&reference| project.item_def(reference))
///     .find(|(index, _)| *index == 0)
///     .unwrap();
/// assert_eq!(index, 0);
/// assert_eq!(def.spelling(&env), "price");
/// ```
pub fn resolve_project_files(files: &[ProjectFile], assemblies: &AssemblyEnv) -> ResolvedProject {
    resolve_project_files_impl(files, files.len(), assemblies, None)
}

/// Resolve the first `len` files in compilation order. Pass the entire file
/// list, even if you only want to inspect the first file. A signature in the
/// prefix can belong to an implementation beyond it. Supplying the full list
/// gives the same answers as [`resolve_project_files`] for every file in the
/// prefix.
///
/// # Panics
///
/// Panics if `len > files.len()`.
pub fn resolve_project_files_prefix(
    files: &[ProjectFile],
    len: usize,
    assemblies: &AssemblyEnv,
) -> ResolvedProject {
    resolve_project_files_impl(files, len, assemblies, None)
}

/// Run [`resolve_project_files_prefix`] with tracing enabled. Supply one path
/// per file in `labels` to identify the files in the trace. Labels don't affect
/// name resolution.
///
/// # Panics
///
/// Panics if `len > files.len()`.
#[cfg(feature = "otel")]
pub fn resolve_project_files_prefix_labeled(
    files: &[ProjectFile],
    len: usize,
    labels: &[String],
    assemblies: &AssemblyEnv,
) -> ResolvedProject {
    resolve_project_files_impl(files, len, assemblies, Some(labels))
}

/// The shared Compile-order fold over `files[..horizon]`, with pairing from
/// the whole `files` list. `_labels`, when present, tags each file's
/// `resolve_file` span (`file`) for trace attribution; it is read only under
/// the `otel` feature and never influences the resolution result.
fn resolve_project_files_impl(
    files: &[ProjectFile],
    horizon: usize,
    assemblies: &AssemblyEnv,
    labels: Option<&[String]>,
) -> ResolvedProject {
    let folded = fold::<ResolvedFile>(None, files, horizon, assemblies, labels);
    #[cfg(feature = "surface-reference")]
    surface_reference::assert_surface_fold_agrees(files, assemblies, &folded.files);
    ResolvedProject {
        files: folded.files,
    }
}

/// What the Compile-order fold builds at each item it does not reuse: the
/// full walk ([`ResolvedFile`]) or the surface alone ([`FileSurface`]). Both
/// thread the same state forward, since [`FoldState::advance`] reads only
/// the surface.
pub(crate) trait FoldOutput: PartialEq {
    /// Build the output of `pf` against `state`, the state entering it.
    fn build(pf: &ProjectFile, state: &FoldState, assemblies: &AssemblyEnv) -> Self;
    /// What the item contributes to later files.
    fn surface(&self) -> &FileSurface;
    /// The surface, for [`FoldSlot::complete`].
    fn surface_mut(&mut self) -> &mut FileSurface;
}

impl FoldOutput for ResolvedFile {
    fn build(pf: &ProjectFile, state: &FoldState, assemblies: &AssemblyEnv) -> Self {
        match &pf.file {
            // A signature file owns no `ItemId` range and records nothing at
            // its own slot; it carries its screen, its exported idents'
            // arena, and the stashed surface the paired implementation's
            // slot materialises.
            SourceFile::Sig(sig) => signature_slot(sig, pf, state.preceding(), assemblies),
            SourceFile::Impl(file) => {
                let mut rf = resolve_file(file, state.preceding(), assemblies, &pf.recovery);
                state.stamp(&mut rf);
                rf
            }
        }
    }

    fn surface(&self) -> &FileSurface {
        &self.surface
    }

    fn surface_mut(&mut self) -> &mut FileSurface {
        &mut self.surface
    }
}

impl FoldOutput for FileSurface {
    fn build(pf: &ProjectFile, state: &FoldState, assemblies: &AssemblyEnv) -> Self {
        match &pf.file {
            SourceFile::Sig(sig) => signature_slot(sig, pf, state.preceding(), assemblies).surface,
            SourceFile::Impl(file) => {
                surface_file(file, state.preceding(), assemblies, &pf.recovery)
            }
        }
    }

    fn surface(&self) -> &FileSurface {
        self
    }

    fn surface_mut(&mut self) -> &mut FileSurface {
        self
    }
}

/// What [`fold`] returns: each item's output, whether it was reused, and the
/// state entering the item after the horizon.
pub(crate) struct Folded<T> {
    pub(crate) files: Vec<Arc<T>>,
    pub(crate) reused: Vec<bool>,
    pub(crate) state: FoldState,
}

/// An earlier fold [`fold`] may reuse from: the Compile list it folded, what
/// it built at each item, and how a rebuilt item's contribution is compared
/// with the one it built there.
pub(crate) type Earlier<'a, T> = (&'a [ProjectFile], &'a [Arc<T>], FoldComparison);

/// The Compile-order fold over `files[..horizon]`, with pairing from the whole
/// `files` list, building a `T` at each item. With `prev`, an earlier fold of
/// `prev.0` that returned `prev.1`, an item is reused rather than rebuilt
/// while the state entering it still equals the earlier fold's and its tree
/// and [`SlotInputs`] are the same; a rebuilt item's contribution is compared
/// with the earlier fold's by `prev.2` ([`FileSurface::same_contribution`]).
/// `labels`, when present, tags each rebuilt item's span (`file`) for trace
/// attribution; it is read only under the `otel` feature and never
/// influences the result.
pub(crate) fn fold<T: FoldOutput>(
    prev: Option<Earlier<'_, T>>,
    files: &[ProjectFile],
    horizon: usize,
    assemblies: &AssemblyEnv,
    _labels: Option<&[String]>,
) -> Folded<T> {
    assert!(
        horizon <= files.len(),
        "fold horizon {horizon} exceeds the Compile list ({})",
        files.len()
    );
    let partners_prev = prev.map(|(prev_files, _, _)| signature_partners(prev_files));
    let partners = signature_partners(files);
    let mut state = FoldState::new(assemblies);
    let mut built: Vec<Arc<T>> = Vec::with_capacity(horizon);
    let mut reused = Vec::with_capacity(horizon);
    // True while the threaded state entering this file still equals the
    // earlier fold's at the same index — the reuse precondition. Monotone
    // true→false: once a rebuilt file's contribution differs, every later
    // file sees a different `preceding`, so reuse can never resume.
    let mut in_sync = prev.is_some();
    for (i, pf) in files.iter().take(horizon).enumerate() {
        let earlier =
            prev.zip(partners_prev.as_deref())
                .filter(|((prev_files, prev_built, _), _)| {
                    i < prev_built.len() && i < prev_files.len()
                });
        let slot = FoldSlot::of(files, &partners, &built, i);
        // What the transition reads of the Compile item, besides the
        // surfaces, is the same as in the earlier fold: both reuse and sync
        // require it. (For a reused item `same_tree` already fixes every part
        // of it but the pairing partner, which the rest of the list decides.)
        let same_slot = in_sync
            && earlier.is_some_and(|((prev_files, _, _), partners_prev)| {
                SlotInputs::of(&prev_files[i], partners_prev[i]) == slot.inputs
            });
        let reuse = same_slot
            && earlier.is_some_and(|((prev_files, _, _), _)| same_tree(&prev_files[i], pf));
        reused.push(reuse);
        let output: Arc<T> = if let (true, Some(((_, prev_built, _), _))) = (reuse, earlier) {
            // Same entering state + same tree ⇒ building would return an
            // identical output. Reuse it — an `Arc` refcount bump, *not* a
            // deep clone, so a keystroke's reuse is O(1) per file rather than
            // O(occurrences). `in_sync` stays true (its contribution is the
            // earlier fold's own); a reused file's stamped
            // `preceding_extension_names` already equals the state's, which
            // matches the earlier fold's entering value while `in_sync`.
            Arc::clone(&prev_built[i])
        } else {
            // Per-file span *only* for a rebuilt file (otel), so the fold's
            // cost is attributable per Compile item: `file` is its path
            // (empty when unlabelled), `index` its Compile-order position,
            // `bytes` its source length as a size proxy. A reused file does
            // no work, so it gets no span — its absence is the diagnostic
            // that an edit left it untouched.
            #[cfg(feature = "otel")]
            let _span = {
                let file_path = _labels
                    .and_then(|l| l.get(i))
                    .map(String::as_str)
                    .unwrap_or_default();
                tracing::info_span!(
                    "resolve_file",
                    index = i,
                    bytes = u32::from(pf.file.syntax().text_range().len()),
                    file = file_path,
                )
                .entered()
            };
            let mut output = T::build(pf, &state, assemblies);
            // Completed before the in-sync comparison: the earlier fold's
            // slot holds the completed surface too.
            slot.complete(output.surface_mut(), assemblies.names());
            if let (true, Some(((_, prev_built, comparison), _))) = (in_sync, earlier) {
                // Entering state matched the earlier fold's, so the item base
                // matched and the exports are comparable. Does the rebuild
                // leave what `FoldState::advance` threads unchanged? If so,
                // and the slot is the same, the tail stays reusable.
                in_sync = same_slot
                    && output.surface().same_contribution(
                        prev_built[i].surface(),
                        assemblies.names(),
                        comparison,
                    );
            } else {
                in_sync = false;
            }
            Arc::new(output)
        };
        state.advance(output.surface(), &slot, assemblies.names());
        built.push(output);
    }
    Folded {
        files: built,
        reused,
        state,
    }
}

/// The state the Compile-order fold threads from one file to the next: what
/// the earlier files export ([`ProjectItems`]) and the union of their
/// extension-member names ([`ExtensionNames`]). Its one transition,
/// [`Self::advance`], reads only a file's [`FileSurface`] and its
/// [`FoldSlot`], and is shared by the cold ([`resolve_project_files_impl`])
/// and incremental ([`resolve_project_files_incremental_impl`]) folds, so the
/// two can never disagree on what a file contributes downstream.
///
/// A later file sees an earlier file's extension (in a shared namespace, with
/// no `open`; or through one), never the reverse, so each file is stamped with
/// the union over the files before it; its own names are its own. Scope-blind:
/// a preceding extension in an unrelated namespace still names its call, which
/// only declines more.
pub(crate) struct FoldState {
    preceding: ProjectItems,
    ext: ExtensionNames,
}

impl FoldState {
    /// The state entering the first Compile item.
    fn new(assemblies: &AssemblyEnv) -> Self {
        FoldState {
            preceding: ProjectItems {
                assembly_core_attribute_aliases: Arc::new(
                    assemblies.core_attribute_aliases().clone(),
                ),
                ..ProjectItems::default()
            },
            ext: ExtensionNames::default(),
        }
    }

    /// What the earlier files export, which the next file resolves against.
    fn preceding(&self) -> &ProjectItems {
        &self.preceding
    }

    /// Record on `rf` the extension-member names of the files before it,
    /// which its own requests read
    /// ([`ResolvedFile::preceding_extension_names`]).
    fn stamp(&self, rf: &mut ResolvedFile) {
        rf.preceding_extension_names = self.ext.clone();
    }

    /// Advance past the file at `slot`, whose surface is `surface` (already
    /// [completed](FoldSlot::complete)): fold its exports into the project's
    /// items, its extension-member names into the threaded union, and, for an
    /// unpaired headerless implementation, a shadow of its implicit module.
    ///
    /// A signature publishes its screen only when a following implementation
    /// consumes it (an unpaired signature constrains nothing — FCS-probed),
    /// and the implementation's index is the screen's materialisation rank;
    /// the paired implementation's own value and case exports are dropped
    /// under its signature's screen ([`ProjectItems::extend_with`]).
    pub(crate) fn advance(
        &mut self,
        surface: &FileSurface,
        slot: &FoldSlot<'_>,
        names: &NameTable,
    ) {
        let SlotInputs {
            partner,
            kind,
            headerless,
            qnof,
        } = slot.inputs;
        let paired_screen = slot
            .paired_signature
            .and_then(|(_, sig)| sig.sig_screen.as_deref());
        self.preceding
            .extend_with(surface, names, paired_screen, partner);
        // A paired signature's declarations reach later files only once its
        // implementation is checked (FCS adds the signature to the
        // environment later files read at the implementation's slot), so its
        // extension names join the union there, before the implementation's
        // own. An unpaired signature's join at its own slot, which can only
        // decline more.
        if let Some((_, sig)) = slot.paired_signature {
            self.ext.absorb(&sig.extension_names());
        }
        if !(kind == ItemKind::Signature && partner.is_some()) {
            self.ext.absorb(&surface.extension_names());
        }
        // An unpaired headerless implementation: its values live under the
        // implicit filename module, which sema's export model cannot address
        // — shadow the path so a colliding assembly member defers rather
        // than committing where FCS binds the project value. (A paired
        // headerless impl is screened per-name by its signature instead.)
        if partner.is_none() && kind == ItemKind::Implementation && headerless {
            let path = implicit_module_path(qnof);
            if !path.is_empty() {
                self.preceding.note_implicit_module_shadow(names, path);
            }
        }
    }
}

/// Whether a Compile item is an implementation (`.fs`) or a signature
/// (`.fsi`) file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Implementation,
    Signature,
}

/// What the fold's transition ([`FoldState::advance`], [`FoldSlot::complete`])
/// reads of a Compile item itself, as opposed to a [`FileSurface`]. The
/// transition sees the item only through this value, and the incremental
/// fold refolds the files after a rebuilt item unless this value equals the
/// earlier fold's at the same index, so a slot input the transition reads is
/// one the fold compares: a new one is a field here, compared by the derived
/// equality.
///
/// The transition reads one more thing of the slot, the paired signature's
/// surface ([`FoldSlot`]), which is an earlier item's: the incremental fold
/// compares it at the signature's own index
/// ([`FileSurface::same_contribution`]), and while the files before an item
/// are in sync an equal `partner` names a signature whose contribution was
/// found equal there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SlotInputs<'a> {
    /// The item's pairing partner's Compile index ([`signature_partners`]).
    partner: Option<usize>,
    kind: ItemKind,
    /// Whether the file is headerless ([`SourceFile::is_headerless`]): an
    /// unpaired headerless implementation shadows its implicit module.
    headerless: bool,
    /// The file's qualified name of file, which names a headerless file's
    /// implicit module ([`implicit_module_path`]).
    qnof: &'a QualifiedNameOfFile,
}

impl<'a> SlotInputs<'a> {
    /// The slot inputs of `file`, whose pairing partner is `partner`.
    fn of(file: &'a ProjectFile, partner: Option<usize>) -> Self {
        SlotInputs {
            partner,
            kind: match &file.file {
                SourceFile::Impl(_) => ItemKind::Implementation,
                SourceFile::Sig(_) => ItemKind::Signature,
            },
            headerless: file.file.is_headerless(),
            qnof: &file.qnof,
        }
    }
}

/// What the fold knows of a Compile item besides its own surface: the
/// item's [`SlotInputs`] and, for an implementation whose signature sits
/// earlier, that signature's index and surface.
pub(crate) struct FoldSlot<'a> {
    inputs: SlotInputs<'a>,
    paired_signature: Option<(usize, &'a FileSurface)>,
}

impl<'a> FoldSlot<'a> {
    /// The slot of `files[index]`, with `partners` its fold's pairing and
    /// `earlier` the files before it.
    fn of<T: FoldOutput>(
        files: &'a [ProjectFile],
        partners: &[Option<usize>],
        earlier: &'a [Arc<T>],
        index: usize,
    ) -> Self {
        let inputs = SlotInputs::of(&files[index], partners[index]);
        // A signature's own partner is the *later* implementation, so for a
        // signature this is always `None`.
        let paired_signature = inputs
            .partner
            .filter(|&p| p < index)
            .map(|sig| (sig, earlier[sig].surface()));
        FoldSlot {
            inputs,
            paired_signature,
        }
    }

    /// Complete a freshly built `surface` for this slot: an implementation
    /// whose signature sits earlier takes the signature's stashed exports as
    /// its own contribution (provenance = the implementation's slot, def =
    /// the `.fsi`'s; [`FileSurface::append_signature_exports`]).
    fn complete(&self, surface: &mut FileSurface, names: &NameTable) {
        if self.inputs.kind == ItemKind::Implementation
            && let Some((sig_idx, sig)) = self.paired_signature
        {
            surface.append_signature_exports(sig, sig_idx, names);
        }
    }
}

/// The [`ResolvedFile`] a signature file's Compile slot holds, as both the
/// cold and the incremental fold build it: it owns no `ItemId` range and
/// records nothing at its own slot; it carries its screen, its exported
/// idents' arena, the stashed surface the paired implementation's slot
/// materialises, and its type declarations, every one unplaced.
fn signature_slot(
    sig: &SigFile,
    pf: &ProjectFile,
    preceding: &ProjectItems,
    assemblies: &AssemblyEnv,
) -> ResolvedFile {
    let surface = signature_surface(sig, &pf.qnof, assemblies.names());
    let mut rf = ResolvedFile::signature_slot(
        preceding.next_base(),
        surface.screen,
        surface.defs,
        surface.exports,
    );
    contributors::signature_contributions(sig, preceding, assemblies, &mut rf);
    (rf.surface.unplaced_types, rf.surface.unplaced_type_places) = signature_type_decls(sig);
    // The walk resolves no attribute of a signature, so every attribute counts
    // as possibly `[<Extension>]` or `[<AutoOpen>]`. Later files see the
    // signature's declarations, so its extension names are what they read.
    rf.surface.extension_names =
        extension_names::file_extension_names(sig.syntax(), false, &|_, _| true);
    rf.surface.damage = extension_names::damage(sig.syntax(), &pf.recovery);
    rf.recovery = pf.recovery.clone();
    rf
}

/// A signature's type and exception names, each declaration unplaced: a
/// later file sees the signature's type, which may not be the
/// implementation's ([`FileSurface::unplaced_types`]). With them, each
/// declaration's full path and generic arity where the module structure
/// gives it ([`FileSurface::unplaced_type_places`]); an exception's arity
/// is 0.
fn signature_type_decls(sig: &SigFile) -> (HashMap<String, usize>, model::TypePlaces) {
    let mut counts: HashMap<String, usize> = HashMap::default();
    let type_names = sig
        .syntax()
        .descendants_of::<TypeDefn>()
        .filter_map(|defn| defn.long_id().and_then(|li| li.idents().last()));
    let exception_names = sig
        .syntax()
        .descendants_of::<ExceptionDefnDecl>()
        .filter_map(|exn| exn.union_case().and_then(|c| c.ident()));
    for name in type_names.chain(exception_names) {
        *counts.entry(id_text(&name).to_string()).or_default() += 1;
    }
    let mut places = model::TypePlaces::default();
    for fragment in sig.modules() {
        let container = match fragment.kind() {
            ModuleOrNamespaceKind::NamedModule => header_long_id_path(&fragment),
            ModuleOrNamespaceKind::DeclaredNamespace | ModuleOrNamespaceKind::GlobalNamespace => {
                Some(
                    fragment
                        .long_id()
                        .map(|li| li.idents().map(|t| id_text(&t).to_string()).collect())
                        .unwrap_or_default(),
                )
            }
            _ => None,
        };
        if let Some(container) = container {
            signature_type_places(&container, fragment.sig_decls(), &mut places);
        }
    }
    (counts, places)
}

/// The full path and generic arity of each type and exception `decls`
/// declares under `container`, nested modules' included.
fn signature_type_places(
    container: &[String],
    decls: impl Iterator<Item = SigDecl>,
    places: &mut model::TypePlaces,
) {
    signature_type_places_under(&mut container.to_vec(), decls, places);
}

/// [`signature_type_places`] with the container path as one buffer, a nested
/// module's segments pushed for its subtree and popped after: a path copied
/// per level is quadratic in the nesting depth.
fn signature_type_places_under(
    container: &mut Vec<String>,
    decls: impl Iterator<Item = SigDecl>,
    places: &mut model::TypePlaces,
) {
    let mut place = |name: &SyntaxToken, arity: usize| {
        let name = id_text(name).to_string();
        let mut path = container.to_vec();
        path.push(name.clone());
        places.entry(name).or_default().push((path, arity));
    };
    let mut nested = Vec::new();
    for decl in decls {
        match decl {
            SigDecl::Types(types) => {
                for defn in types.defns() {
                    if let Some(name) = defn.long_id().and_then(single_ident) {
                        place(&name, defn.typar_decls().map_or(0, |t| t.typars().count()));
                    }
                }
            }
            SigDecl::Exception(exn) => {
                if let Some(name) = exn.union_case().and_then(|c| c.ident()) {
                    place(&name, 0);
                }
            }
            SigDecl::NestedModule(nm) => nested.push(nm),
            SigDecl::Open(_)
            | SigDecl::ModuleAbbrev(_)
            | SigDecl::Val(_)
            | SigDecl::HashDirective(_) => {}
        }
    }
    for nm in nested {
        if let Some(li) = nm.long_id() {
            let depth = container.len();
            container.extend(li.idents().map(|t| id_text(&t).to_string()));
            signature_type_places_under(container, nm.sig_decls(), places);
            container.truncate(depth);
        }
    }
}

/// Whether two Compile items are the **same file**: equal kind and
/// [`QualifiedNameOfFile`] (a rename can change the QNOF and with it the
/// pairing, so it must invalidate reuse), and the same **tree instance** —
/// [`SyntaxNode`] equality is *identity*, not structural (pinned by the
/// LSP's `syntax_node_equality_is_identity_not_structural` test): two clones
/// of one parsed tree compare equal, two independent parses of identical text
/// do not. So this answers "is `new` the very tree that produced `prev`'s
/// resolution?" — true only when the file was reused verbatim (the LSP's
/// stage-1 per-file parse cache hands back a clone on a hit). A *false*
/// answer is always safe (the file is recomputed); a false *positive* is
/// impossible (distinct instances never compare equal), so a reuse decision
/// built on this can never serve a resolution from the wrong tree.
pub(crate) fn same_tree(prev: &ProjectFile, new: &ProjectFile) -> bool {
    prev.qnof == new.qnof
        // The same tree read with a different [`SyntaxRecovery`] is not the same
        // input: recovery is an argument to `resolve_file`, and it decides
        // whether the file's annotations may be believed at all. One tree can
        // carry two readings — a handle clones freely, and the
        // bare-`ImplFile` entry points supply `Unretained` for trees a
        // [`ProjectFile`] caller gives a real reading — so identity alone would
        // reuse a resolution the cold fold would not produce.
        && prev.recovery == new.recovery
        && match (&prev.file, &new.file) {
            (SourceFile::Impl(a), SourceFile::Impl(b)) => a.syntax() == b.syntax(),
            (SourceFile::Sig(a), SourceFile::Sig(b)) => a.syntax() == b.syntax(),
            _ => false,
        }
}

/// Resolve an edited list of implementations. The result is the same as
/// [`resolve_project`] on `new_files`, but the resolver can reuse earlier
/// results. For example, changing the body of a function can leave everything
/// later files see unchanged.
///
/// Pass the original input `prev_files` and its result `prev` together. You
/// must use the same `assemblies` as before. If references changed, call
/// [`resolve_project`] again. This function can't detect a change of
/// environment.
pub fn resolve_project_incremental(
    prev_files: &[ImplFile],
    prev: &ResolvedProject,
    new_files: &[ImplFile],
    assemblies: &AssemblyEnv,
) -> ResolvedProject {
    resolve_project_files_incremental_impl(
        &impl_only_files(prev_files),
        prev,
        &impl_only_files(new_files),
        new_files.len(),
        assemblies,
        None,
        FoldComparison::EveryField,
    )
    .0
}

/// Resolve a project after an edit, including any changes to signatures. Each
/// entry in the second result is `true` if the resolver reused that file's
/// previous result and `false` if it resolved the file again.
///
/// Supply the complete file lists before and after the edit, each with its own
/// [qualified names](crate::qualified_names). Use the result `prev` for
/// `prev_files` and the same `assemblies`. If references changed, start again
/// with [`resolve_project_files`].
pub fn resolve_project_files_incremental(
    prev_files: &[ProjectFile],
    prev: &ResolvedProject,
    new_files: &[ProjectFile],
    assemblies: &AssemblyEnv,
) -> (ResolvedProject, Vec<bool>) {
    resolve_project_files_incremental_impl(
        prev_files,
        prev,
        new_files,
        new_files.len(),
        assemblies,
        None,
        FoldComparison::EveryField,
    )
}

/// Run [`resolve_project_files_incremental`] for the first `len` files. Supply
/// both full file lists so [`signature_partners`] can still find
/// implementations beyond the prefix. The previous result may cover fewer or
/// more files, but it must come from `prev_files` and the same `assemblies`.
///
/// # Panics
///
/// Panics if `len > new_files.len()`.
pub fn resolve_project_files_prefix_incremental(
    prev_files: &[ProjectFile],
    prev: &ResolvedProject,
    new_files: &[ProjectFile],
    len: usize,
    assemblies: &AssemblyEnv,
) -> (ResolvedProject, Vec<bool>) {
    resolve_project_files_incremental_impl(
        prev_files,
        prev,
        new_files,
        len,
        assemblies,
        None,
        FoldComparison::EveryField,
    )
}

/// Run [`resolve_project_incremental`] and report which files it reused. The
/// second result has one entry per new file, in compilation order. A `true`
/// entry means the resolver returned the previous [`ResolvedFile`] for that
/// file.
///
/// Use `prev` with the original `prev_files` and the same `assemblies`.
pub fn resolve_project_incremental_with_reuse(
    prev_files: &[ImplFile],
    prev: &ResolvedProject,
    new_files: &[ImplFile],
    assemblies: &AssemblyEnv,
) -> (ResolvedProject, Vec<bool>) {
    resolve_project_files_incremental_impl(
        &impl_only_files(prev_files),
        prev,
        &impl_only_files(new_files),
        new_files.len(),
        assemblies,
        None,
        FoldComparison::EveryField,
    )
}

/// Run [`resolve_project_files_prefix_incremental`] with a path in `labels` for
/// each new file. Only files that need resolving again produce a trace span.
/// Use the same `assemblies` as before.
///
/// # Panics
///
/// Panics if `len > new_files.len()`.
#[cfg(feature = "otel")]
pub fn resolve_project_files_prefix_incremental_labeled(
    prev_files: &[ProjectFile],
    prev: &ResolvedProject,
    new_files: &[ProjectFile],
    len: usize,
    labels: &[String],
    assemblies: &AssemblyEnv,
) -> (ResolvedProject, Vec<bool>) {
    resolve_project_files_incremental_impl(
        prev_files,
        prev,
        new_files,
        len,
        assemblies,
        Some(labels),
        FoldComparison::EveryField,
    )
}

/// Test whether omitting one [`FoldField`] from the comparison causes incorrect
/// reuse. The inputs follow [`resolve_project_files_prefix_incremental`]. The
/// resulting answers may be wrong by design.
///
/// # Panics
///
/// Panics if `len > new_files.len()`.
#[cfg(feature = "test-support")]
pub fn resolve_project_files_prefix_incremental_all_but(
    prev_files: &[ProjectFile],
    prev: &ResolvedProject,
    new_files: &[ProjectFile],
    len: usize,
    assemblies: &AssemblyEnv,
    skipped: FoldField,
) -> (ResolvedProject, Vec<bool>) {
    resolve_project_files_incremental_impl(
        prev_files,
        prev,
        new_files,
        len,
        assemblies,
        None,
        FoldComparison::AllBut(skipped),
    )
}

/// The shared incremental fold, returning the result and a per-file reuse vector
/// (`reused[i]` = file `i` was reused verbatim). `_labels`, when present, tags
/// each *recomputed* file's `resolve_file` span (`file`) for trace attribution;
/// it is read only under the `otel` feature and never influences the result.
/// `comparison` is how a rebuilt file's contribution is compared with
/// `prev`'s ([`FileSurface::same_contribution`]).
fn resolve_project_files_incremental_impl(
    prev_files: &[ProjectFile],
    prev: &ResolvedProject,
    new_files: &[ProjectFile],
    horizon: usize,
    assemblies: &AssemblyEnv,
    labels: Option<&[String]>,
    comparison: FoldComparison,
) -> (ResolvedProject, Vec<bool>) {
    let folded = fold(
        Some((prev_files, &prev.files, comparison)),
        new_files,
        horizon,
        assemblies,
        labels,
    );
    (
        ResolvedProject {
            files: folded.files,
        },
        folded.reused,
    )
}

/// The source position that stamps a top-level module / namespace header's
/// [`ExportDecl`](model::ExportDecl)s — its `longId` start, or the node start for
/// an anonymous / empty header. Provenance only; no Stage-2 derivation reads it.
fn module_header_pos(module: &ModuleOrNamespace) -> borzoi_cst::syntax::TextSize {
    module
        .long_id()
        .and_then(|li| li.idents().next())
        .map(|t| t.fcs_range().start())
        .unwrap_or_else(|| module.syntax().text_range().start())
}

/// The module-path prefix that qualifies a file's exports, or `None` for an
/// anonymous (header-less) module. A `namespace` carries no directly-bound
/// values (only modules/types live under it), so only a `NamedModule`
/// contributes a value-qualifying prefix.
fn module_prefix(module: &ModuleOrNamespace) -> Option<Vec<String>> {
    match module.kind() {
        ModuleOrNamespaceKind::NamedModule => module
            .long_id()
            .map(|li| li.idents().map(|t| id_text(&t).to_string()).collect()),
        ModuleOrNamespaceKind::Anon
        | ModuleOrNamespaceKind::DeclaredNamespace
        | ModuleOrNamespaceKind::GlobalNamespace => None,
    }
}

impl<'a> Resolver<'a> {
    fn new(
        preceding: &'a ProjectItems,
        assemblies: &'a AssemblyEnv,
        prescan: &'a Prescan,
        recovery: &'a SyntaxRecovery,
        walk: Walk,
    ) -> Self {
        Resolver {
            short_fsharp_opens: Vec::new(),
            walk,
            preceding,
            assemblies,
            item_base: preceding.next_base(),
            recovery,
            prescan,
            scope: OpenScope::block_start(
                implicit_open_groups(assemblies),
                implicit_shortening_prefixes(assemblies),
                open_scope::BlockHeader {
                    auto_open_type_shadow_names: HashMap::default(),
                    rec_module_names: HashSet::default(),
                    access_floor: None,
                    in_exporting_module: false,
                    attributed_module: None,
                    recursive: false,
                },
            ),
            windows: Windows::default(),
            lexical: lexical::Lexical::new(assemblies.names()),
            index: indexes::Indexes::default(),
            labels: labels::LabelTable::default(),
            out: output::Output::default(),
        }
    }

    /// Append one [`ExportDecl`](model::ExportDecl) to the file's source-ordered declaration list,
    /// stamping it with the current [`Lexical::anonymous_root`](crate::resolve::lexical::Lexical::anonymous_root). The single
    /// append point (`docs/export-decl-model-plan.md` Stage 2): a decl is added
    /// wherever a legacy export writer fires, so the cross-file derivations in
    /// [`ProjectItems::extend_with`](model::ProjectItems::extend_with) reproduce
    /// today's ordering by construction.
    pub(super) fn push_export_decl(
        &mut self,
        path: DeclPath,
        pos: borzoi_cst::syntax::TextSize,
        kind: model::ExportDeclKind,
    ) {
        self.push_export_decl_stamped(path, pos, kind, self.lexical.anonymous_root);
    }

    /// [`Self::push_export_decl`] with the
    /// [`ExportDecl::anonymous_root`](model::ExportDecl::anonymous_root) stamp
    /// given: `false` for a decl whose path is absolute, so later files can
    /// address it from an anonymous file too.
    pub(super) fn push_export_decl_stamped(
        &mut self,
        path: DeclPath,
        pos: borzoi_cst::syntax::TextSize,
        kind: model::ExportDeclKind,
        anonymous_root: bool,
    ) {
        let decl = model::ExportDecl {
            path,
            pos: model::DeclPos::Own(pos),
            anonymous_root,
            kind,
        };
        // The walk is never screened: a signature replaces this file's own
        // identities only when the fold publishes them.
        if let Some(member) = decl.member_path(&self.out.items, false) {
            let names = self.assemblies.names();
            self.index
                .member_decl_counts
                .update_id(names, member.id(), |count| *count += 1);
        }
        self.out.export_decls.push(decl);
    }

    /// The current container extended by `segments`: the path of a
    /// declaration the walk is at.
    pub(super) fn decl_path<S: AsRef<str>>(&self, segments: &[S]) -> DeclPath {
        DeclPath::under(
            self.assemblies.names(),
            self.lexical.container_path.id(),
            segments,
        )
    }

    /// Attach a case's type-qualified path to the most recently appended
    /// [`ExportDecl`](model::ExportDecl), which must be the [`model::ExportDeclKind::Item`] just
    /// pushed for this case (both
    /// [`export_type_qualified_case`](Self::export_type_qualified_case) call sites
    /// invoke it immediately after the item's decl append — no other decl can
    /// intervene). Feeds the `type_qualified_cases` derivation.
    pub(super) fn set_last_decl_type_qualified(&mut self, tq: DeclPath) {
        match self.out.export_decls.last_mut().map(|d| &mut d.kind) {
            Some(model::ExportDeclKind::Item { type_qualified, .. }) => {
                debug_assert!(
                    type_qualified.is_none(),
                    "type-qualified path set twice on one case item decl"
                );
                *type_qualified = Some(tq);
            }
            other => debug_assert!(
                false,
                "set_last_decl_type_qualified expects a trailing Item decl, found {other:?}"
            ),
        }
    }

    /// Whether a **project** `[<AutoOpen>]` module that is *visible from the
    /// current site* sits directly in `namespace` — checked per-namespace at each
    /// type-position lookup ([`Self::project_shadow_at`]), not
    /// pre-aggregated: sema does not model such a module's contents, so it may
    /// provide a name the tiered walk cannot reach at this reading. *Which*
    /// names those could be is bounded by the file-global pre-scans behind
    /// [`Self::project_type_named`] and [`Self::project_module_named`], which is
    /// how the shadow that rides on this predicate stays name-keyed.
    ///
    /// A same-file `module private` is filtered against the site exactly as
    /// [`Self::project_auto_open_submodules_in`] filters it — visible only from
    /// within its own container. Skipping that filter would veto readings FCS
    /// resolves: fsc-verified that `namespace N` + `[<AutoOpen>] module private
    /// Auto` leaves a later `namespace Other` + `open N` binding the *referenced
    /// assembly*'s `N.Foo`, while the same use inside `namespace N` binds
    /// `N.Auto.Foo`. The earlier-file half arrives already privacy-filtered by
    /// `finish()`.
    fn project_auto_open_module_in_namespace(&self, namespace: &[String]) -> bool {
        self.index
            .auto_open_module_paths
            .iter()
            .any(|(p, private)| {
                model::is_directly_in(p, namespace)
                    && (!private || self.lexical.container_path.starts_with(namespace))
            })
            || self.preceding.has_auto_open_module_in_namespace(namespace)
    }

    /// Record one `[<AutoOpen>]` module declaration — the single writer for
    /// [`Indexes::auto_open_module_paths`](crate::resolve::indexes::Indexes::auto_open_module_paths), so the same-file view and the
    /// cross-file export (the `finish()` privacy filter) can never disagree
    /// on what was declared.
    pub(super) fn record_auto_open_module(&mut self, path: Vec<String>, is_private: bool) {
        self.index.auto_open_module_paths.push((path, is_private));
    }

    /// Demote every **assembly-rooted** resolution this file recorded to
    /// [`DeferredReason::IncompleteAssemblies`] when the env's projection is
    /// incomplete — see that variant for why the uncertainty is wholesale.
    ///
    /// Applied once over the *finished* maps rather than at each recording site.
    /// The maps are write-only during the walk (nothing reads back what it
    /// recorded), so sweeping at the end is equivalent to demoting at every
    /// insert — and it is equivalent by construction, which the per-site version
    /// is not: that one holds only while somebody keeps finding all the sites,
    /// and `Resolution` is recorded into two maps here and a third in inference.
    fn seal_assembly_readings(&mut self) {
        if !self.assemblies.identities_incomplete() {
            return;
        }
        // The census follows the seal. A sealed occurrence is a decline the
        // resolver *made* — it had an answer and withdrew it — so leaving it
        // unattributed would report the one mode where nothing assembly-rooted
        // may be trusted as the mode where nothing declined. The seal is
        // wholesale, so the cause is too.
        let sealed = model::DeclineSite::pre_walk(model::DeclineCause::IncompleteAssemblies);
        for (range, res) in self
            .out
            .resolutions
            .iter_mut()
            .chain(self.out.attribute_resolutions.iter_mut())
        {
            let before = *res;
            *res = res.sealed_under_incomplete_projection();
            if *res != before {
                self.out.decline_sites.entry(*range).or_insert(sealed);
            }
        }
    }

    /// The census invariant the type path *can* guarantee, checked rather than
    /// argued: every [`DeferredReason::ShadowableType`] carries a
    /// [`model::DeclineSite`].
    ///
    /// That reason is produced by exactly one recording shell
    /// (`resolve_type_path`) over exactly one total decision enum
    /// (`TypePathResolution`, whose `Deferred` cannot be constructed without a
    /// cause), so the coverage is structural and the assertion only has to
    /// notice if that structure is ever broken — a second producer, or a shell
    /// that forgets to record.
    ///
    /// Deliberately **not** extended to `QualifiedAccess` / `UnboundName`. Most
    /// of those are dotted-path *tail* segments deferred because member
    /// resolution is a later phase, not because any guard declined them, and
    /// asserting a cause there would force one to be invented. Their
    /// unattributed share is a number to watch on real corpora
    /// (`borzoi-corpus-diff`), not an invariant.
    ///
    /// Debug-only: it walks the whole map, and a release LSP should not pay for
    /// a diagnostic cross-check. Every test in the workspace runs it.
    fn debug_assert_shadowable_types_are_attributed(&self) {
        if cfg!(debug_assertions) {
            for (range, res) in &self.out.resolutions {
                debug_assert!(
                    *res != Resolution::Deferred(DeferredReason::ShadowableType)
                        || self.out.decline_sites.contains_key(range),
                    "type-position deferral at {range:?} names no guard;                      a second producer of ShadowableType has appeared, or the                      recording shell stopped recording"
                );
            }
        }
    }

    /// The two commit maps answer at disjoint ranges, checked rather than
    /// asserted in prose.
    ///
    /// Every consumer of the union relies on it: the LSP chains the maps to
    /// navigate an attribute name (and `borzoi-corpus-diff` grades exactly what
    /// that chain serves), and [`ResolvedFile::committed_resolution_at`] answers
    /// from whichever map holds a range. A collision would make any one's
    /// verdict depend on which map it happened to look in first — a wrong
    /// answer, arrived at silently.
    ///
    /// It holds because an attribute name's range is written where no other name
    /// is: `resolve_attribute_type` keys on the attribute path's own
    /// `rangeOfLid`, which no expression or type occurrence shares.
    ///
    /// Debug-only, like the census cross-check beside it; every test in the
    /// workspace runs it.
    fn debug_assert_commit_maps_are_disjoint(&self) {
        if cfg!(debug_assertions) {
            for range in self.out.attribute_resolutions.keys() {
                debug_assert!(
                    !self.out.resolutions.contains_key(range),
                    "attribute and main resolutions both answer at {range:?}; \
                     the union a consumer reads is no longer unambiguous"
                );
            }
        }
    }

    /// An [opaque region](ResolvedFile::opaque_regions) is a promise that the
    /// walk resolves no name in it that a binder there could capture — the
    /// claim binder completeness reads every binder there as declined by.
    /// Checked rather than trusted. An attribute's *name* is resolved wherever
    /// it is ([`Output::attribute_resolutions`](crate::resolve::output::Output::attribute_resolutions)), but it is a type use, which no
    /// value or type parameter in the region can capture.
    fn debug_assert_opaque_regions_record_nothing(&self) {
        if cfg!(debug_assertions) {
            for region in &self.out.opaque_regions {
                let model::OpaqueRegion::Range(r) = region else {
                    continue;
                };
                for range in self.out.resolutions.keys() {
                    debug_assert!(
                        !r.contains_range(*range),
                        "the walk records a resolution at {range:?} inside the opaque region {r:?}"
                    );
                }
            }
        }
    }

    /// In debug builds, assert that every export and every placed type names a
    /// declaration def ([`DefSpace::Declaration`]): what a later file reads of
    /// this one must not depend on what any body binds.
    fn debug_assert_declarations_name_declaration_defs(&self) {
        if cfg!(debug_assertions) {
            for item in &self.out.items {
                if let model::ExportDef::Own(def) = item.def {
                    debug_assert_eq!(
                        def.space(),
                        DefSpace::Declaration,
                        "the export of {:?} names a local def",
                        self.out.defs[def]
                    );
                }
            }
            for placed in &self.out.placed_types {
                debug_assert_eq!(
                    placed.def.space(),
                    DefSpace::Declaration,
                    "the placed type {:?} names a local def",
                    placed.path
                );
            }
        }
    }

    /// Note `open FSharp.X` (or `open global.FSharp.X`, whose `path` has
    /// lost its marker) at `at`: it also opens FSharp.Core's
    /// `Microsoft.FSharp.X`, which the walk doesn't read
    /// ([`Self::withhold_short_fsharp_opens`]).
    pub(super) fn note_short_fsharp_open(
        &mut self,
        path: &[String],
        interps: &[state::OpenInterpretation],
        at: &SyntaxNode,
    ) {
        if path.first().map(String::as_str) != Some("FSharp")
            || !self.assemblies.withholds_fsharp_opens()
        {
            return;
        }
        let full = format!("Microsoft.{}", path.join("."));
        if self.assemblies.fsharp_core_opens().names(&full).is_none() {
            return;
        }
        let block_end = at
            .ancestors()
            .find(|a| {
                borzoi_cst::syntax::NestedModuleDecl::can_cast(a.kind())
                    || ModuleOrNamespace::can_cast(a.kind())
            })
            .map_or(at.text_range().end(), |b| b.text_range().end());
        let readings = interps
            .iter()
            .map(|i| match i {
                state::OpenInterpretation::Module(p)
                | state::OpenInterpretation::AssemblyModule(p)
                | state::OpenInterpretation::Reading(p) => p.join("."),
            })
            .collect();
        self.short_fsharp_opens.push(state::ShortFSharpOpen {
            range: at.text_range(),
            block_end,
            full,
            readings,
        });
    }

    /// Take away what a short `open FSharp.X` would change. F# also opens
    /// FSharp.Core's `Microsoft.FSharp.X` there, which the walk doesn't
    /// read, so an answer whose first written name that `open` brings
    /// ([`FSharpCoreOpens`](crate::assembly_env::FSharpCoreOpens)) may be
    /// the wrong one. Of the short `open`s before the answer and in scope,
    /// the last that brings the name decides; an attribute's name counts
    /// with `Attribute` added (alone, where the answer is so named), and
    /// where F# reads a type only types,
    /// modules and namespaces count. The answer stays if it is:
    ///
    /// - one of the declarations that `open` gives for the name, or, past
    ///   the first written name, one under it;
    /// - one the `open`'s own readings reach (a library's root `FSharp.X`,
    ///   which F# ranks above FSharp.Core's), directly under the reading;
    /// - a declaration of this file after the `open`.
    ///
    /// Otherwise it becomes [`DeferredReason::ShadowableType`]. Run once the
    /// walk is over, so no answer the walk reads back changes: one pass over
    /// the answers in the order of the file, beside the `open`s in scope.
    fn withhold_short_fsharp_opens(&mut self, root: &SyntaxNode) {
        let Some(first) = self.short_fsharp_opens.first() else {
            return;
        };
        let from = first.range.end();
        let table = self.assemblies.fsharp_core_opens();
        let heads = written_heads(root, from);
        let text = root.to_string();
        let item_defs: crate::hash::HashMap<model::ItemId, DefId> = self
            .out
            .items
            .iter()
            .filter_map(|item| match item.def {
                model::ExportDef::Own(def) => Some((item.id, def)),
                _ => None,
            })
            .collect();
        let mut answers: Vec<(TextRange, Resolution, bool)> = [
            (false, &self.out.resolutions),
            (true, &self.out.attribute_resolutions),
        ]
        .into_iter()
        .flat_map(|(attribute, map)| {
            map.iter()
                .filter(move |(range, res)| {
                    range.start() >= from
                        && !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved)
                })
                .map(move |(&range, &res)| (range, res, attribute))
        })
        .collect();
        answers.sort_by_key(|(range, _, attribute)| (range.start(), range.end(), *attribute));
        let opens = &self.short_fsharp_opens;
        let names_of = |i: usize| {
            table
                .names(&opens[i].full)
                .into_iter()
                .flat_map(|n| n.keys())
        };
        // The `open`s in scope, innermost last, and for each name the ones
        // among them that bring it. Blocks nest, so the `open` whose block
        // ends first is the last one in.
        let mut active: Vec<usize> = Vec::new();
        let mut bringing: crate::hash::HashMap<&str, Vec<usize>> = Default::default();
        let mut next = 0;
        let mut withheld: Vec<(bool, TextRange)> = Vec::new();
        for (range, res, attribute) in answers {
            let retire = |active: &mut Vec<usize>,
                          bringing: &mut crate::hash::HashMap<&str, Vec<usize>>,
                          pos: TextSize| {
                while let Some(&top) = active.last() {
                    if opens[top].block_end >= pos {
                        break;
                    }
                    active.pop();
                    for name in names_of(top) {
                        if let Some(stack) = bringing.get_mut(name.as_str()) {
                            stack.pop();
                        }
                    }
                }
            };
            while next < opens.len() && opens[next].range.end() <= range.start() {
                retire(&mut active, &mut bringing, opens[next].range.start());
                active.push(next);
                for name in names_of(next) {
                    bringing.entry(name.as_str()).or_default().push(next);
                }
                next += 1;
            }
            retire(&mut active, &mut bringing, range.end());
            let head = heads.get(&range.start()).cloned().unwrap_or_else(|| {
                let written = text.get(usize::from(range.start())..usize::from(range.end()));
                let name = written.map(|w| w.trim_start_matches("``").trim_end_matches("``"));
                WrittenHead {
                    name: name.map(str::to_string),
                    first: true,
                    single: true,
                    in_type: false,
                }
            });
            let Some(name) = head.name.as_deref() else {
                continue;
            };
            // F# reads an attribute `[<X>]` as `XAttribute` first, and as
            // `X` only where that finds nothing.
            let suffixed = format!("{name}Attribute");
            let read_suffixed = match res {
                Resolution::Entity(h) => {
                    let e = self.assemblies.entity(h);
                    let spelled = e.source_name.as_deref().unwrap_or(&e.name);
                    spelled.split('`').next() == Some(suffixed.as_str())
                }
                _ => false,
            };
            let candidates: &[&str] = match (attribute && head.single, read_suffixed) {
                (true, true) => &[&suffixed],
                (true, false) => &[name, &suffixed],
                (false, _) => &[name],
            };
            // Where F# reads a type, only the types, modules and namespaces
            // an `open` brings count.
            let type_space = attribute || head.in_type;
            let counts = |d: &&CoreDecl| {
                !type_space || matches!(d, CoreDecl::Entity(_) | CoreDecl::Namespace(_))
            };
            let brings = |i: usize, c: &str| {
                table
                    .names(&opens[i].full)
                    .and_then(|n| n.get(c))
                    .is_some_and(|decls| !type_space || decls.iter().any(|d| counts(&d)))
            };
            let Some(decider) = candidates
                .iter()
                .filter_map(|c| {
                    bringing
                        .get(c)
                        .and_then(|s| s.iter().rev().copied().find(|&i| brings(i, c)))
                })
                .max()
            else {
                continue;
            };
            let open = &opens[decider];
            let names = table.names(&open.full);
            let decls: Vec<&CoreDecl> = candidates
                .iter()
                .filter_map(|c| names.and_then(|n| n.get(*c)))
                .flatten()
                .filter(counts)
                .collect();
            let declared_after = match res {
                Resolution::Local(def) => Some(def),
                Resolution::Item(id) => item_defs.get(&id).copied(),
                _ => None,
            }
            .is_some_and(|d| self.out.defs[d].range.start() > open.range.end());
            let stands = declared_after
                || if head.first {
                    self.is_opened_declaration(res, &decls, &open.readings)
                } else {
                    self.is_under_opened_declaration(res, &decls, &open.readings, name)
                };
            if !stands {
                withheld.push((attribute, range));
            }
        }
        let site = model::DeclineSite::pre_walk(model::DeclineCause::OpaqueOpen);
        for (attribute, range) in withheld {
            let map = if attribute {
                &mut self.out.attribute_resolutions
            } else {
                &mut self.out.resolutions
            };
            map.insert(range, Resolution::Deferred(DeferredReason::ShadowableType));
            self.out.decline_sites.entry(range).or_insert(site);
        }
    }

    /// Whether `res`, the answer at a short `open`'s name, is one of the
    /// declarations `decls` it gives for it, or is directly under one of the
    /// `open`'s own `readings`.
    fn is_opened_declaration(
        &self,
        res: Resolution,
        decls: &[&CoreDecl],
        readings: &[String],
    ) -> bool {
        let env = self.assemblies;
        let given = decls.iter().any(|d| match (*d, res) {
            (CoreDecl::Entity(a), Resolution::Entity(b)) => *a == b,
            (CoreDecl::Member { parent, idx }, Resolution::Member { parent: p, idx: i }) => {
                *parent == p && *idx == i
            }
            (CoreDecl::UnionCase { union, case }, Resolution::UnionCase { union: u, case: c }) => {
                *union == u && *case == c
            }
            _ => false,
        });
        let parent = |full: &str| {
            full.rsplit_once('.')
                .map_or(String::new(), |(p, _)| p.to_string())
        };
        let read = match res {
            Resolution::Entity(h) | Resolution::UnionCase { union: h, .. } => {
                let p = parent(&env.entity_full_name(h));
                readings.contains(&p)
            }
            Resolution::Member { parent: h, .. } => {
                let full = env.entity_full_name(h);
                let p = parent(&full);
                readings.iter().any(|r| *r == full || *r == p)
            }
            _ => false,
        };
        given || read
    }

    /// Whether `res`, an answer past a short `open`'s name `head`, is under
    /// a type, module or namespace the `open` gives for `head` (`decls`), or
    /// under `head` in one of its own `readings`.
    fn is_under_opened_declaration(
        &self,
        res: Resolution,
        decls: &[&CoreDecl],
        readings: &[String],
        head: &str,
    ) -> bool {
        let env = self.assemblies;
        let owner = match res {
            Resolution::Entity(h)
            | Resolution::Member { parent: h, .. }
            | Resolution::UnionCase { union: h, .. } => env.entity_full_name(h),
            _ => return false,
        };
        let under = |p: &str| {
            owner == p
                || owner
                    .strip_prefix(p)
                    .is_some_and(|rest| rest.starts_with('.'))
        };
        decls.iter().any(|d| match d {
            CoreDecl::Entity(h) => under(&env.entity_full_name(*h)),
            CoreDecl::Namespace(p) => under(p),
            CoreDecl::Member { .. } | CoreDecl::UnionCase { .. } => false,
        }) || readings.iter().any(|r| under(&format!("{r}.{head}")))
    }

    /// Close the walk: seal what it read from the assemblies, check what
    /// it recorded, and hand on its [`Output`](output::Output).
    fn finish(mut self) -> output::Output {
        self.seal_assembly_readings();
        self.debug_assert_shadowable_types_are_attributed();
        self.debug_assert_commit_maps_are_disjoint();
        self.debug_assert_opaque_regions_record_nothing();
        self.debug_assert_declarations_name_declaration_defs();
        self.windows.assert_closed();
        self.out
    }

    /// Add `def` to the file's arena: to the local space while the walk is
    /// inside an expression ([`Windows::in_expression`]), and to the
    /// declaration space otherwise. A declaration under a module whose
    /// attributes may be error-level is filed against the innermost one
    /// ([`Indexes::under_attributed_module`](indexes::Indexes::under_attributed_module));
    /// a local one is used only inside it.
    fn intern(&mut self, def: Def) -> DefId {
        let space = if self.windows.in_expression() {
            DefSpace::Local
        } else {
            DefSpace::Declaration
        };
        let id = self.out.defs.push(space, def);
        if let (DefSpace::Declaration, Some(module)) = (space, self.scope.attributed_module) {
            self.index.under_attributed_module.insert(id, module);
        }
        id
    }

    /// Record **why** the occurrence at `range` declined, for the census
    /// ([`ResolvedFile::decline_site`](model::ResolvedFile::decline_site)).
    ///
    /// First writer wins. A decline is often reached through several guards in
    /// sequence — the tiered walk declines, then a downstream fallback declines
    /// the same head again — and the *earliest* one is the specific answer
    /// while the later ones are the general shape of "and so we deferred".
    /// Last-write-wins would replace every precise cause with the broadest one.
    fn record_decline(&mut self, range: TextRange, site: model::DeclineSite) {
        self.out.decline_sites.entry(range).or_insert(site);
    }

    /// Record one decline against the one range that names **the path**: its
    /// whole span, first segment through last.
    ///
    /// A consumer asks by range, and FCS names a dotted path by its full
    /// `rangeOfLid` — so that is the range that must answer. For a single
    /// segment it is the token itself, which is also what the resolution map is
    /// keyed by.
    ///
    /// Deliberately **no individual segment**, not even the head. Every segment
    /// of a dotted path defers on its own account whatever the guard did: sema
    /// models neither module-as-def nor member access, and it defers a source
    /// namespace qualifier even when the whole assembly lookup succeeds. Those
    /// deferrals exist without the guard, so attributing them to it would price
    /// the guard by the path's *length* and make a fully-qualified BCL path
    /// look like several declines. The rule the census documents holds in both
    /// directions this way: a decline the ladder caused is attributed, and one
    /// waiting on a later phase is not.
    fn record_path_decline(&mut self, segs: &[SyntaxToken], site: model::DeclineSite) {
        let (Some(first), Some(last)) = (segs.first(), segs.last()) else {
            return;
        };
        self.record_decline(
            TextRange::new(first.fcs_range().start(), last.fcs_range().end()),
            site,
        );
    }

    /// Defer `range` **because a guard fired**, naming the guard in the same
    /// breath: the [`DeferredReason::QualifiedAccess`] resolution and the
    /// census entry are written together, so the pair cannot come apart.
    ///
    /// The two maps deliberately answer at *different* ranges — the resolution
    /// at the head segment, the cause at the whole path
    /// ([`Self::record_path_decline`] explains why the census is path-keyed) —
    /// which is exactly what makes the pairing easy to break by hand and
    /// impossible to check afterwards by comparing keys.
    ///
    /// **Only a guard verdict belongs here.** The value walk's *other*
    /// `QualifiedAccess` deferrals are the prefix/tail segments of a path that
    /// resolved fine, deferred because sema models neither module-as-def nor
    /// member access; attributing those would price a guard by the path's
    /// length. They are not a discipline the reader has to keep: in
    /// `resolve/assembly.rs` they exist only inside an
    /// [`AssemblyPath::Resolved`](state::AssemblyPath) payload, and
    /// `AssemblyPath::decline_cause` maps `Resolved`/`NoMatch` to `None`
    /// exhaustively, so a *declining* reading there cannot be spelled without a
    /// cause and both of its readers turn that cause into a recorded
    /// [`model::DeclineSite`].
    ///
    /// There is deliberately no `ShadowableType`-style debug assertion over
    /// `QualifiedAccess`. That one is sound because
    /// `Resolver::defer_shadowable_type` writes a resolution *only* for a
    /// single-segment path, where the segment range and the path range
    /// coincide; a multi-segment guard verdict here writes the two at different
    /// keys, so the same range-keyed check would fail on correct code.
    fn defer_with_cause(
        &mut self,
        range: TextRange,
        segs: &[SyntaxToken],
        site: model::DeclineSite,
    ) {
        self.record(range, Resolution::Deferred(DeferredReason::QualifiedAccess));
        self.record_path_decline(segs, site);
    }

    /// Record that the occurrence at `range` resolves to `res`.
    ///
    /// The one writer of the resolution map, so the one place to refuse a
    /// commit no route may make: a union case whose representation is
    /// `private` to a container this site is outside
    /// ([`Self::case_usable_here`]). Every route that reaches such a case —
    /// an `open`, `U.X`, `M.X`, a pattern — declines here, with the cause.
    ///
    /// Nor may a use commit to a name [`Self::withheld`] withholds.
    fn record(&mut self, range: TextRange, res: Resolution) {
        let declined = if !self.case_usable_here(res) {
            Some((
                DeclineCause::CaseRepresentationInaccessible,
                DeferredReason::UnboundName,
            ))
        } else {
            self.withheld(res)
        };
        let res = match declined {
            None => res,
            Some((cause, reason)) => {
                self.record_decline(range, model::DeclineSite::pre_walk(cause));
                Resolution::Deferred(reason)
            }
        };
        self.out.resolutions.insert(range, res);
    }

    /// Why a use at the current walk position may not commit to `res`, with
    /// the reason its deferral gives, or `None` where it may.
    ///
    /// - [`DeclineCause::EntityAttributed`]: `res` is behind an entity that
    ///   may carry an error-level attribute
    ///   ([`Self::behind_attributed_entity`]).
    /// - [`DeclineCause::IncompleteAssemblies`]: some reference went unread
    ///   ([`AssemblyEnv::identities_incomplete`]), and `res` is a declaration
    ///   of this file that an `open` in scope here follows
    ///   ([`Self::opened_over`]). FCS adds an `open`'s contents over what
    ///   came before it, so the unread assembly may declare a namesake the
    ///   `open` brings in and FCS binds instead. A name an `open` of the
    ///   file's own module brought in declines too: that `open` may name an
    ///   unread assembly's module of the same path.
    /// - [`DeclineCause::OpaqueBinder`]: `res` is an export that only takes the
    ///   name ([`model::ExportDef::Opaque`]).
    ///
    /// Every route that commits a use asks this.
    pub(super) fn withheld(&self, res: Resolution) -> Option<(DeclineCause, DeferredReason)> {
        if let Resolution::Item(id) = res
            && self.item_is_opaque(id)
        {
            return Some((DeclineCause::OpaqueBinder, DeferredReason::UnboundName));
        }
        if self.behind_attributed_entity(res) {
            return Some((DeclineCause::EntityAttributed, DeferredReason::UnboundName));
        }
        if self.assemblies.identities_incomplete()
            && self.own_def(res).is_some_and(|def| self.opened_over(def))
        {
            return Some((
                DeclineCause::IncompleteAssemblies,
                DeferredReason::IncompleteAssemblies,
            ));
        }
        None
    }

    /// Whether an `open` in scope at the current walk position follows the
    /// declaration `def` of this file: one written after it
    /// ([`Self::opened_after`]), or, once an earlier `namespace global`
    /// block of the file held an `open` ([`Unknowable::GlobalBlockOpen`]),
    /// whose contents FCS carries into the blocks after it, an `open` at the
    /// start of the current block, which follows every declaration of the
    /// blocks before it.
    fn opened_over(&self, def: DefId) -> bool {
        self.opened_after(def)
            || (self.out.unknowables.contains(Unknowable::GlobalBlockOpen)
                && self
                    .index
                    .block_starts
                    .last()
                    .is_some_and(|&start| u32::from(self.out.defs[def].range.start()) < start))
    }

    /// The declaration of this file `res` names, if it names one.
    fn own_def(&self, res: Resolution) -> Option<DefId> {
        match res {
            Resolution::Local(def) => Some(def),
            Resolution::Item(id) => {
                let local = id.index().checked_sub(self.item_base as usize)?;
                self.out.items.get(local).and_then(ExportedItem::def)
            }
            _ => None,
        }
    }

    /// Whether `res` names something FCS may leave unresolved at this site
    /// because an entity it is reached through may carry an error-level
    /// attribute: `[<Obsolete(…, true)>]` or `[<CompilerMessage(…, IsError =
    /// true)>]` (`CheckEntityAttributes`).
    ///
    /// FCS checks every module and type a qualified path names on its way to
    /// the item (`SendEntityPathToSink`), and an error-level attribute on one
    /// raises before the item is recorded; it checks the module an `open` or
    /// a module abbreviation names, and the same attribute abandons the
    /// declaration, so nothing it would bring into scope is. A use outside a
    /// module reaches what the module declares through one or the other, so:
    ///
    /// - a project declaration under a module that may carry one
    ///   ([`attributes_may_be_error_level`](decls::attributes_may_be_error_level)),
    ///   when the site is outside that module
    ///   ([`Indexes::under_attributed_module`](indexes::Indexes::under_attributed_module),
    ///   [`ProjectItems::is_attributed_module_item`](model::ProjectItems::is_attributed_module_item));
    ///   a site inside it names the declaration by a path that starts below
    ///   it, which FCS does not check against it;
    /// - a referenced-assembly entity, member or union case any entity of
    ///   whose enclosing chain, itself included, carries one
    ///   ([`AssemblyEnv::use_rejected_on_path`](crate::AssemblyEnv::use_rejected_on_path)).
    ///
    /// Both over-approximate: an `open` of a module nested in an attributed
    /// one checks only the nested module, and an attributed type named
    /// where it is the item is recorded, with the error. Neither is a wrong
    /// commit to decline.
    ///
    /// A type an earlier file declares directly in a namespace
    /// ([`Resolution::EarlierFileType`]) is under no module.
    pub(super) fn behind_attributed_entity(&self, res: Resolution) -> bool {
        let def = match res {
            Resolution::Local(def) => def,
            Resolution::Item(id) => match id.index().checked_sub(self.item_base as usize) {
                Some(local) => match self.out.items.get(local).and_then(ExportedItem::def) {
                    Some(def) => def,
                    None => return false,
                },
                None => return self.preceding.is_attributed_module_item(id),
            },
            Resolution::Entity(handle)
            | Resolution::Member { parent: handle, .. }
            | Resolution::UnionCase { union: handle, .. } => {
                return self.assemblies.use_rejected_on_path(handle);
            }
            Resolution::EarlierFileType { .. }
            | Resolution::Deferred(_)
            | Resolution::Unresolved => return false,
        };
        self.index
            .under_attributed_module
            .get(&def)
            .is_some_and(|module| !self.lexical.container_path.prefix_ids().contains(module))
    }

    /// Whether a use at the current walk position may commit to `res`.
    ///
    /// `false` exactly for a union case whose representation is `private`
    /// (`type U = private X | Y`) to a container the site is outside. FCS
    /// keeps such a case where the type is visible — an `open` brings it in,
    /// `U.X` finds it — and rejects the use (FS1093); a module-qualified `M.X`
    /// skips it (`IsTyconReprAccessible`) and looks on. The selection queries
    /// therefore keep seeing the case, so it shadows what FCS lets it shadow,
    /// and every route asks this before it commits.
    ///
    /// The other ways a case is out of reach — a `private` type, a `private`
    /// enclosing module — hide it from selection outright
    /// ([`ExportedItem::access_root_len`]), so they never reach here.
    pub(super) fn case_usable_here(&self, res: Resolution) -> bool {
        let root = match res {
            Resolution::Local(def) => self.index.case_repr_roots.get(&def).map(Vec::as_slice),
            Resolution::Item(id) => match id.index().checked_sub(self.item_base as usize) {
                Some(local) => self.out.items[local].repr_access_root.as_deref(),
                None => self.preceding.case_repr_root(id),
            },
            _ => None,
        };
        root.is_none_or(|root| self.lexical.container_path.starts_with(root))
    }

    /// Record an **or-pattern alias**: a later alternative spelling a name the
    /// first alternative binds. It resolves exactly like a use of that binder,
    /// and is additionally remembered as an alias — see
    /// [`ResolvedFile::is_or_pattern_alias`].
    fn record_or_pattern_alias(&mut self, range: TextRange, res: Resolution) {
        self.record(range, res);
        self.out.or_pattern_aliases.insert(range);
    }
}

/// Whether a `type` definition is an *augmentation* (`type T with member …`):
/// its head names an *existing* type, not a new definition, so it must not be
/// re-interned as a fresh binder. FCS encodes it as an object-model repr
/// carrying a `with` in place of the `=`.
fn is_type_augmentation(defn: &TypeDefn) -> bool {
    matches!(defn.repr(), Some(TypeDefnRepr::ObjectModel(om)) if om.is_augmentation())
}

/// Whether `defn` augments a type in either shape a file can write it: an
/// implementation's `type T with …` ([`is_type_augmentation`], a tuple
/// type's included), or a signature's, which puts the `with` directly on the
/// definition with no representation. What a file declares of the types it
/// augments (its extension names) reads both shapes.
pub(super) fn is_any_augmentation(defn: &TypeDefn) -> bool {
    is_type_augmentation(defn) || is_signature_with_block(defn)
}

/// Whether `defn` is a signature's `type T with … end`: a `with` directly on
/// a definition with no representation. It augments `T`, or, with a
/// single-identifier head, may declare it (an opaque type whose block holds
/// its members), which FCS checks against the implementation.
fn is_signature_with_block(defn: &TypeDefn) -> bool {
    defn.repr().is_none()
        && defn
            .syntax()
            .children_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| t.kind() == SyntaxKind::WITH_TOK)
}

/// The sole identifier token of a single-segment type name (`type T`), or
/// `None` for a qualified head (`type A.B with …` — an augmentation of an
/// existing nested type, never a fresh definition) or a malformed/empty name.
/// A bare `global` head is its token, whose name ([`id_text`]) is the escaped
/// ``` ``global`` ```'s, where FCS names the type `` `global` `` (#1416).
fn single_ident(li: LongIdent) -> Option<SyntaxToken> {
    let mut idents = li.idents();
    let first = idents.next()?;
    idents.next().is_none().then_some(first)
}

/// The single, unqualified identifier a type-abbreviation right-hand side names,
/// after stripping enclosing parens — FCS's `StripParenTypes (SynType.LongIdent
/// (SynLongIdent([name], _, _)))` shape. `None` for a qualified, generic, or
/// otherwise compound target. This is the syntactic half of FCS's
/// `TyconCoreAbbrevThatIsReallyAUnion` (`CheckDeclarations.fs`): such a target is
/// a union *case* rather than a type reference when it either names no type in
/// scope or equals the type being defined (`type X = X`).
fn abbrev_target_single_ident(ty: &Type) -> Option<SyntaxToken> {
    match ty {
        Type::Paren(p) => p.inner().as_ref().and_then(abbrev_target_single_ident),
        Type::LongIdent(t) => t.long_ident().and_then(single_ident),
        _ => None,
    }
}

/// The active-pattern name of a `let`-binding head, if it is one — either the
/// nullary form (`let (|Foo|Bar|) = …`, a [`Pat::Named`] carrying an
/// [`ActivePatName`]) or the function form (`let (|Foo|Bar|) x = …`, a
/// [`Pat::LongIdent`] carrying one). `None` for any ordinary head.
fn active_pat_name_of(pat: &Pat) -> Option<ActivePatName> {
    match pat {
        Pat::Named(p) => p.active_pat_name(),
        Pat::LongIdent(p) => p.active_pat_name(),
        _ => None,
    }
}

/// The curried-**parameter** count of an active-pattern `let`-binding head — its
/// [`ActivePatternShape::arity`]. The two head forms `active_pat_name_of`
/// accepts differ here: the *function* form (`let (|DivBy|_|) d n = …`, a
/// [`Pat::LongIdent`]) carries its curried args syntactically, and the last one
/// is the matched value, so the parameter count is `args().count() − 1`
/// (`checked_sub` guards the degenerate arg-less shape). The *bare-name*
/// (point-free) form (`let (|P|_|) = …`, a [`Pat::Named`]) carries **no**
/// syntactic argument list — its parameter count is invisible here (FCS derives
/// it from the inferred type) — so it is `None`, not `Some(0)`. Any non-head
/// pattern (never reached, since `active_pat_name_of` already filtered) is
/// likewise `None`.
fn active_pattern_param_arity(head: &Pat) -> Option<usize> {
    match head {
        Pat::LongIdent(p) => p.args().count().checked_sub(1),
        _ => None,
    }
}

/// The dotted-path segments (`idText`-normalised) of a plain [`Type::LongIdent`]
/// — `Demo.Calc` of `open type Demo.Calc`. `None` for any compound / generic /
/// exotic type form (`open type Foo<int>`, an array, …), which we do not model.
fn type_long_ident_path(ty: &Type) -> Option<Vec<String>> {
    let Type::LongIdent(t) = ty else {
        return None;
    };
    let segs: Vec<String> = t
        .long_ident()?
        .idents()
        .map(|t| id_text(&t).to_string())
        .collect();
    (!segs.is_empty()).then_some(segs)
}

/// The ranges of the declarations in `file` that FCS drops unchecked: each
/// `let`, `do`, standalone expression or `extern` directly in a namespace
/// block (`namespace N`, `namespace rec N`, `namespace global`). FCS's
/// `CheckLetOrDoInNamespace` reports FS0201 (bar a bare `do ()`) and the
/// declaration contributes nothing: its binders join no environment and no
/// module, and neither its attributes nor its right-hand side are checked. A
/// standalone expression and an `extern` reach it as a `let`
/// (`ElimSynModuleDeclExpr`, the parser's `cPrototype`). So a later use of a
/// name it declares binds whatever else is in scope under the name.
///
/// Computed once per file: a block's kind is read from its header, which for
/// a headerless file means scanning the whole block.
pub(crate) fn dropped_in_namespace(file: &ImplFile) -> HashSet<TextRange> {
    file.modules()
        .filter(|block| {
            matches!(
                block.kind(),
                ModuleOrNamespaceKind::DeclaredNamespace | ModuleOrNamespaceKind::GlobalNamespace
            )
        })
        .flat_map(|block| block.decls().collect::<Vec<_>>())
        .filter(|decl| {
            matches!(
                decl,
                ModuleDecl::Let(_) | ModuleDecl::Expr(_) | ModuleDecl::Extern(_)
            )
        })
        .map(|decl| decl.syntax().text_range())
        .collect()
}

/// Every nested-module name declared anywhere under `decls` (all depths),
/// for the `rec`-block pre-scan ([`OpenScope::rec_module_names`](crate::resolve::open_scope::OpenScope::rec_module_names)): inside
/// `module rec` / `namespace rec`, a later-declared module is already in
/// scope, so its name must veto multi-segment type paths the source-ordered
/// walk would otherwise resolve into a same-path assembly type. Every header
/// segment counts (a compound `module A.B = …` declares both), and non-rec
/// nested modules are scanned too — the rec scope makes them all
/// forward-visible.
pub(crate) fn collect_nested_module_names(
    decls: impl Iterator<Item = borzoi_cst::syntax::ModuleDecl>,
    out: &mut HashSet<String>,
) {
    use borzoi_cst::syntax::ModuleDecl;
    for decl in decls {
        if let ModuleDecl::NestedModule(nm) = decl {
            if let Some(li) = nm.long_id() {
                for seg in li.idents() {
                    out.insert(id_text(&seg).to_string());
                }
            }
            collect_nested_module_names(nm.decls(), out);
        }
    }
}

/// Whether a type definition may rename or impersonate a core attribute
/// ([`crate::assembly_env::CORE_ATTRIBUTE_NAMES`]): it is named like one, or
/// it is an abbreviation with any target token spelled like one, however the
/// target is written (parenthesised, `global.`-rooted, applied). Token-level,
/// so no target syntax escapes it; a spurious match only withdraws trust in
/// written attribute names. The definition's own attribute lists are not
/// read: using an attribute renames nothing.
pub(super) fn type_defn_renames_core_attribute(defn: &TypeDefn) -> bool {
    type_defn_renames_attribute(defn, crate::assembly_env::CORE_ATTRIBUTE_NAMES)
}

/// Whether an `exception` is named like a core attribute
/// ([`crate::assembly_env::CORE_ATTRIBUTE_NAMES`]): it declares a type, which
/// an attribute's written name resolves to as readily as a `type`'s, so the
/// name proves nothing (FCS-graded: FCS then rejects the attribute rather than
/// reading it as FSharp.Core's).
pub(super) fn exception_named_like_core_attribute(exn: &ExceptionDefnDecl) -> bool {
    exn.union_case()
        .and_then(|case| case.ident())
        .is_some_and(|name| crate::assembly_env::CORE_ATTRIBUTE_NAMES.contains(&&*id_text(&name)))
}

/// [`type_defn_renames_core_attribute`], for the attributes written `names`.
pub(super) fn type_defn_renames_attribute(defn: &TypeDefn, names: &[&str]) -> bool {
    let spelled_core = |t: &SyntaxToken| names.contains(&&*id_text(t));
    let named_core = defn
        .long_id()
        .and_then(|li| li.idents().last())
        .is_some_and(|name| spelled_core(&name));
    let aliases_core = matches!(defn.repr(), Some(TypeDefnRepr::Abbrev(a))
        if a.syntax()
            .descendants_with_tokens()
            .filter_map(|el| el.into_token())
            .any(|t| spelled_core(&t)));
    named_core || aliases_core
}

/// Whether the attribute lists mark a module or type `[<AutoOpen>]`.
///
/// Matched on the attribute's last path segment, so an **aliased**
/// `AutoOpenAttribute` (`type AO = Microsoft.FSharp.Core.AutoOpenAttribute`,
/// then `[<AO>]`) reads as absent. fsc warns on that aliasing precisely
/// because its own project-graph dependency resolution misses it too
/// (FS3561), and every consumer here shares the blind spot — auto-open
/// module publication as much as the borrowed-name markers
/// ([`model::SigScreen::auto_open_type_containers`]). Resolving attribute
/// identity properly is the fix; treating unrecognised attributes as
/// possibly-auto-open would defer across ordinary code instead.
/// The case screen a **signature** file hands later files: every identifier
/// it spells. A signature declares and annotates and never evaluates, so this
/// is a superset of the names it can put in bare scope — through whatever
/// channel, an `[<AutoOpen>]` only the signature carries among them — and a
/// later file commits no assembly union case of any of them.
fn attrs_auto_open(attrs: impl Iterator<Item = AttributeList>) -> bool {
    attrs
        .flat_map(|list| list.attributes().collect::<Vec<_>>())
        .filter_map(|attr| attr.type_name())
        .filter_map(|li| li.idents().last())
        .any(|seg| matches!(&*id_text(&seg), "AutoOpen" | "AutoOpenAttribute"))
}

#[cfg(test)]
mod placed_type_index_tests {
    use super::*;
    use borzoi_cst::parser::parse;

    /// A full walk indexes its placed types by def; a surface walk, whose
    /// file lends only its surface, builds no index.
    #[test]
    fn only_a_full_walk_indexes_its_placed_types() {
        let parsed = parse("module M\ntype A = int\ntype B() = class end\n");
        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        let recovery = SyntaxRecovery::of(&parsed);
        let file = ImplFile::cast(parsed.root).expect("impl file");
        let env = AssemblyEnv::default();
        let preceding = ProjectItems::default();
        let full = walk_file(&file, &preceding, &env, &recovery, Walk::Full);
        let defs: Vec<DefId> = full.placed_type_defs().collect();
        assert_eq!(defs.len(), 2, "{defs:?}");
        for (index, def) in defs.into_iter().enumerate() {
            assert_eq!(full.placed_type_index(def), u32::try_from(index).ok());
        }
        let surface = walk_file(&file, &preceding, &env, &recovery, Walk::Surface);
        assert_eq!(surface.placed_type_of_def, None);
    }
}

#[cfg(test)]
mod signature_surface_tests {
    use std::path::PathBuf;

    use super::*;
    use borzoi_cst::parser::parse_sig;

    /// Every signature *container* must declare its `[<AutoOpen>]` types to
    /// the screen, whatever shape its header takes — a named `module M.N`, a
    /// namespace-direct `module N`, or (here) the **implicit filename
    /// module** of a headerless `.fsi`. Opening such a container publishes
    /// the type's static members, which an abbreviation borrows from the
    /// abbreviated type, so its hidden-value marker must stay
    /// `HiddenNames::Borrowed` and the open-fold generation bump must not
    /// move before the assembly fold (`ProjectItems::opaque_hidden_value_modules`).
    ///
    /// This shape is pinned on the screen directly rather than through an
    /// FCS differential: the RefLib fixture declares no *root-level* module,
    /// so an implicit filename module has nothing to collide with and the
    /// behaviour has no observable use site. The collidable shapes are swept
    /// in `auto_open_type_matrix_agrees_with_fcs`.
    #[test]
    fn every_container_shape_reports_its_auto_open_types() {
        for (label, src, expected) in [
            (
                "headerless",
                "[<AutoOpen>]\ntype Alias = Target.T\n",
                vec!["Shared".to_string()],
            ),
            (
                "named module",
                "module ProbeNs.Shared\n\n[<AutoOpen>]\ntype Alias = Target.T\n",
                vec!["ProbeNs".to_string(), "Shared".to_string()],
            ),
            (
                "namespace-direct module",
                "namespace ProbeNs\n\nmodule Shared =\n    [<AutoOpen>]\n    type Alias = Target.T\n",
                vec!["ProbeNs".to_string(), "Shared".to_string()],
            ),
        ] {
            let parsed = parse_sig(src);
            assert!(parsed.errors.is_empty(), "{label}: {:?}", parsed.errors);
            let sig = SigFile::cast(parsed.root).expect("signature file");
            let qnof = crate::qualified_names(
                &[SourceFile::Sig(sig.clone())],
                &[PathBuf::from("/p/Shared.fsi")],
            )
            .pop()
            .expect("one qnof");
            let env = AssemblyEnv::default();
            let surface = signature_surface(&sig, &qnof, env.names());
            assert!(
                surface.screen.auto_open_type_containers.contains(&expected),
                "{label}: {expected:?} missing from {:?}",
                surface.screen.auto_open_type_containers
            );
        }
    }
}

/// Declaration defs are numbered whether or not bodies are walked
/// (`docs/resolve-what-a-request-reads-plan.md`, D2): a binder inside an
/// expression is a local def, in a space of its own, so adding one moves no
/// declaration's [`DefId`].
#[cfg(test)]
mod def_space_tests {
    use super::*;
    use borzoi_cst::parser::parse;
    use proptest::prelude::*;

    /// An expression with `p` in scope, binding some locals of its own.
    fn body() -> impl Strategy<Value = String> {
        let leaf = prop_oneof![
            Just("p".to_string()),
            Just("(let y = p in y)".to_string()),
            Just("((fun z -> z) p)".to_string()),
            Just("(match p with w -> w)".to_string()),
            Just("(List.head [ for i in [ p ] -> i ])".to_string()),
            Just("(let rec go n = if n then p else go true in go false)".to_string()),
        ];
        leaf.prop_recursive(2, 6, 2, |inner| {
            (inner.clone(), inner).prop_map(|(a, b)| format!("(let q = {a} in {b})"))
        })
    }

    /// One top-level declaration of a module, given its index (for unique
    /// names) and the body each of its bodies takes.
    #[derive(Debug, Clone)]
    enum Decl {
        Let,
        Union,
        Class,
        Nested,
    }

    fn render(decls: &[(Decl, String)]) -> String {
        let mut src = String::from("module M\n");
        for (k, (decl, body)) in decls.iter().enumerate() {
            let line = match decl {
                Decl::Let => format!("let f{k} p = {body}\n"),
                Decl::Union => format!("type U{k} = A{k} | B{k} of int\n"),
                Decl::Class => format!("type C{k}() =\n    member this.M{k} p = {body}\n"),
                Decl::Nested => format!("module N{k} =\n    let g{k} p = {body}\n"),
            };
            src.push_str(&line);
        }
        src
    }

    fn resolve_src(src: &str) -> ResolvedFile {
        let parsed = parse(src);
        assert!(parsed.errors.is_empty(), "{src}\n{:?}", parsed.errors);
        let recovery = SyntaxRecovery::of(&parsed);
        let file = ImplFile::cast(parsed.root).expect("an implementation file");
        resolve_file(
            &file,
            &ProjectItems::default(),
            &AssemblyEnv::default(),
            &recovery,
        )
    }

    /// What a later file names an earlier one's declarations by.
    fn declaration_defs(rf: &ResolvedFile) -> (Vec<model::ExportDef>, Vec<DefId>) {
        (
            rf.surface.exports.items.iter().map(|e| e.def).collect(),
            rf.placed_type_defs().collect(),
        )
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn a_body_edit_moves_no_declaration_def(
            decls in proptest::collection::vec(
                (
                    prop_oneof![
                        Just(Decl::Let),
                        Just(Decl::Union),
                        Just(Decl::Class),
                        Just(Decl::Nested),
                    ],
                    body(),
                ),
                1..8,
            ),
            edit in any::<prop::sample::Index>(),
            extra in body(),
        ) {
            let before = render(&decls);
            let k = edit.index(decls.len());
            let mut edited = decls.clone();
            edited[k].1 = format!("(let extra = {extra} in {})", edited[k].1);
            let after = render(&edited);
            let (before_rf, after_rf) = (resolve_src(&before), resolve_src(&after));
            prop_assert_eq!(
                declaration_defs(&before_rf),
                declaration_defs(&after_rf),
                "before:\n{}\nafter:\n{}",
                before,
                after
            );
        }
    }
}

#[cfg(test)]
mod contribution_tests {
    use super::*;
    use borzoi_cst::parser::parse;

    fn resolve_one(src: &str, env: &AssemblyEnv) -> ResolvedFile {
        let p = parse(src);
        assert!(
            p.errors.is_empty(),
            "parse errors in {src:?}: {:?}",
            p.errors
        );
        let recovery = SyntaxRecovery::of(&p);
        let file = ImplFile::cast(p.root).expect("impl file");
        resolve_file(&file, &ProjectItems::default(), env, &recovery)
    }

    /// A body-only edit that adds a *local* binder must not count as an export
    /// contribution change: it adds a local def and its resolutions, and
    /// leaves every export's qualified path, `ItemId`, accessibility, case-ness
    /// and declaration `DefId` untouched, so a downstream file's resolution is
    /// unaffected and the incremental fold must keep the suffix reusable. The
    /// paired `assert_ne!` pins that the files *do* differ, so the contribution
    /// check is genuinely ignoring the local difference, not the whole diff.
    #[test]
    fn body_local_binder_does_not_change_export_contribution() {
        let env = AssemblyEnv::default();
        let before = resolve_one("module M\nlet f x = x\nlet g = 1\n", &env);
        let after = resolve_one("module M\nlet f x = (let y = x in y)\nlet g = 1\n", &env);
        assert!(
            before.surface.same_contribution(
                &after.surface,
                env.names(),
                FoldComparison::EveryField
            ),
            "a body-local binder must not change the downstream contribution"
        );
        assert_ne!(
            before, after,
            "the files genuinely differ (defs/resolutions); the contribution check \
             must ignore that local difference, not miss a real one"
        );
    }

    /// The counterpart: an edit that adds a *top-level* export IS a contribution
    /// change (a new qualified path / `ItemId`), so the check must return false.
    #[test]
    fn added_export_changes_contribution() {
        let env = AssemblyEnv::default();
        let before = resolve_one("module M\nlet f = 1\n", &env);
        let after = resolve_one("module M\nlet f = 1\nlet h = 2\n", &env);
        assert!(
            !before.surface.same_contribution(
                &after.surface,
                env.names(),
                FoldComparison::EveryField
            ),
            "a new top-level export must change the contribution"
        );
    }
}

/// Env-free unit tests for the resolution-explain trace
/// ([`ResolutionTrace`](model::ResolutionTrace)) — the per-`open`
/// perturbs-resolution record. They pin the trace *mechanics* (which mechanisms
/// an open kind triggers, source order, `global.` stripping, transition
/// attribution, the generation barrier) against an empty [`AssemblyEnv`], where
/// an unresolvable `open` deterministically perturbs resolution; the end-to-end
/// "a perturbing open explains a deferred dotted head" is exercised by the
/// corpus-diff consumer against a real project.
#[cfg(test)]
mod trace_tests {
    use super::*;
    use borzoi_cst::parser::parse;
    use borzoi_cst::syntax::{AstNode, ImplFile};
    use model::ProjectItems;

    fn resolve_one(src: &str) -> ResolvedFile {
        let parsed = parse(src);
        assert!(
            parsed.errors.is_empty(),
            "snippet has parse errors {src:?}: {:?}",
            parsed.errors
        );
        let recovery = SyntaxRecovery::of(&parsed);
        let file = ImplFile::cast(parsed.root).expect("impl file");
        resolve_file(
            &file,
            &ProjectItems::default(),
            &AssemblyEnv::default(),
            &recovery,
        )
    }

    #[test]
    fn an_open_type_sets_unmodelled_and_perturbs_resolution() {
        // `open type Foo` always sets `unmodelled_open_active` (its nested types
        // are unmodelled, so qualified paths defer); with `Foo` unresolvable in
        // an empty env it also sets `opaque_value_open` (bare names) and raises
        // the generation barrier. So it perturbs resolution.
        let rf = resolve_one("module M\nopen type Foo\n");
        let opens = &rf.resolution_trace().opens;
        assert_eq!(opens.len(), 1);
        let o = &opens[0];
        assert!(o.is_type);
        assert_eq!(o.path, vec!["Foo".to_string()]);
        assert!(o.opacity.unmodelled);
        assert!(o.opacity.opaque_value);
        assert!(o.opacity.perturbs_resolution());
    }

    #[test]
    fn a_namespace_open_that_brings_nothing_does_not_perturb_resolution() {
        // `open System` in an empty env resolves to no entity — it brings
        // nothing into scope and raises no barrier, so it perturbs no later
        // resolution: none of the four mechanisms triggers.
        let rf = resolve_one("module M\nopen System\n");
        let opens = &rf.resolution_trace().opens;
        assert_eq!(opens.len(), 1);
        assert!(!opens[0].is_type);
        assert_eq!(opens[0].path, vec!["System".to_string()]);
        assert!(
            !opens[0].opacity.perturbs_resolution(),
            "a bring-nothing namespace open must not read as perturbing"
        );
    }

    #[test]
    fn opens_are_traced_in_source_order_with_global_stripped() {
        let rf = resolve_one("module M\nopen System\nopen global.Foo.Bar\n");
        let opens = &rf.resolution_trace().opens;
        assert_eq!(opens.len(), 2);
        assert_eq!(opens[0].path, vec!["System".to_string()]);
        // `global.` is stripped to the namespace actually opened.
        assert_eq!(opens[1].path, vec!["Foo".to_string(), "Bar".to_string()]);
        assert!(
            opens[0].range.start() < opens[1].range.start(),
            "opens are recorded in source order"
        );
    }

    #[test]
    fn a_generation_only_barrier_is_not_labelled_clean() {
        // The three opaque flags are monotone within a block, so of two `open
        // type`s only the FIRST flips them false→true; the SECOND records no
        // boolean transition. But the generation barrier bumps on EVERY such
        // open, so the second's `staled_earlier` fires — and it perturbs
        // resolution (it stales earlier entries). Capturing the barrier is what
        // stops the second open being mislabelled `clean` (codex review round 3:
        // an all-false-boolean open that still defers a later head).
        let rf = resolve_one("module M\nopen type A\nopen type B\n");
        let opens = &rf.resolution_trace().opens;
        assert_eq!(opens.len(), 2);
        assert!(opens[0].opacity.unmodelled, "the first open flips the flag");
        // The second flips no boolean flag (monotone) …
        assert!(!opens[1].opacity.opaque_value);
        assert!(!opens[1].opacity.opaque_dotted);
        assert!(!opens[1].opacity.unmodelled);
        // … yet it raised the barrier, so it is not clean.
        assert!(
            opens[1].opacity.staled_earlier,
            "the generation barrier bumps on the second open too"
        );
        assert!(
            opens[1].opacity.perturbs_resolution(),
            "a barrier-only open must not read as clean"
        );
    }
}

/// Direct (FCS-free) unit tests pinning the trickiest
/// [`ExportDecl`](model::ExportDecl) derivations of `extend_with`
/// (`docs/export-decl-model-plan.md` Stage 2). These reach the `pub(super)`
/// boundary internals (the decl list and the folded [`ProjectItems`] indices)
/// that the external test crate cannot, so they can fail meaningfully on a
/// broken derivation rather than only through end-to-end resolution. The
/// whole-corpus scaffold proves equivalence at scale; these lock the three
/// derivations a naive migration would silently change (the plan's pitfalls).
#[cfg(test)]
mod export_decl_tests {
    use super::*;
    use borzoi_cst::parser::parse;
    use borzoi_cst::syntax::{AstNode, ImplFile};
    use model::{ExportDeclKind, ProjectItems};

    /// The one env every test here resolves against: a declaration's path is
    /// an id in its env's table, so a file and the indices folded from it, or
    /// two files compared, must share one.
    fn env() -> &'static AssemblyEnv {
        static ENV: std::sync::OnceLock<AssemblyEnv> = std::sync::OnceLock::new();
        ENV.get_or_init(AssemblyEnv::default)
    }

    fn resolve_one(src: &str) -> ResolvedFile {
        let parsed = parse(src);
        assert!(
            parsed.errors.is_empty(),
            "snippet has parse errors {src:?}: {:?}",
            parsed.errors
        );
        let recovery = SyntaxRecovery::of(&parsed);
        let file = ImplFile::cast(parsed.root).expect("impl file");
        resolve_file(&file, &ProjectItems::default(), env(), &recovery)
    }

    /// Resolve `src` tolerating parse errors — for recovery / malformed cases.
    fn resolve_lenient(src: &str) -> ResolvedFile {
        let parsed = parse(src);
        let recovery = SyntaxRecovery::of(&parsed);
        let file = ImplFile::cast(parsed.root).expect("impl file");
        resolve_file(&file, &ProjectItems::default(), env(), &recovery)
    }

    /// Resolution never *reads* the recovery reading — it threads it through to
    /// inference, whose annotation gate is its only consumer. So a caller that
    /// stops at resolution gets the same answer under any reading, which is what
    /// licenses the LSP's resolution-only handlers to pass
    /// [`SyntaxRecovery::without_inference`] instead of buying the two extra
    /// parses [`SyntaxRecovery::of_guessed_version`] costs.
    ///
    /// Stated over `ResolvedFile`'s whole modelled content rather than over the
    /// handlers, so it covers every such caller at once — and so a future read
    /// of the reading from inside resolution fails here rather than silently
    /// making those handlers version-sensitive.
    #[test]
    fn resolution_ignores_the_recovery_reading() {
        let sources = [
            "module M\nlet x = 1\nlet y = x\n",
            "module M\ntype T = { a : int }\nlet f (t : T) = t.a\n",
            // Malformed, so the two readings genuinely differ.
            "module M\nlet v : System.String. = failwith \"\"\n",
            "module M\nlet f (x : int[ ) = x\n",
            "module M\ntype Outer =\n    type Nested = int\n",
        ];
        let mut saw_a_difference = false;
        for src in sources {
            let parsed = parse(src);
            let reported = SyntaxRecovery::of(&parsed);
            if !matches!(&reported, SyntaxRecovery::Reported(s) if s.is_empty()) {
                saw_a_difference = true;
            }
            let file = ImplFile::cast(parsed.root).expect("impl file");
            let of_parse = resolve_file(&file, &ProjectItems::default(), env(), &reported);
            let mut without = resolve_file(
                &file,
                &ProjectItems::default(),
                env(),
                &SyntaxRecovery::without_inference(),
            );
            assert_eq!(
                without.recovery,
                SyntaxRecovery::Unretained,
                "the stored reading is what must differ"
            );
            // The reading, and the damage read with it (which only the
            // extension gate and the fold's extension names consult), are
            // the fields that may differ.
            without.recovery = of_parse.recovery.clone();
            without.surface.damage = of_parse.surface.damage.clone();
            assert_eq!(
                of_parse, without,
                "resolution of {src:?} must not depend on the recovery reading"
            );
        }
        assert!(
            saw_a_difference,
            "every source parsed clean, so the two readings never actually differed"
        );
    }

    fn segs(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn anonymous_root_union_case_marks_hidden_and_exports_nothing() {
        // A union case under an anonymous (header-less) top-level module has no
        // cross-file `ExportedItem` (pitfall 1): `export_case` records an
        // `Item { item: None }` decl solely to carry its container's hidden-value
        // marker. Nothing named `A`/`B` is exported, yet the empty container
        // (the anonymous root) folds into `modules_with_hidden_values`.
        let rf = resolve_one("type U = A | B\n");
        assert!(
            rf.surface
                .exports
                .items
                .iter()
                .all(|i| i.name(env()) != "A" && i.name(env()) != "B"),
            "an anonymous-root union case must not be exported"
        );
        let marker_decls: Vec<_> = rf
            .surface
            .export_decls
            .iter()
            .filter(|d| {
                d.anonymous_root && matches!(d.kind, ExportDeclKind::Item { item: None, .. })
            })
            .collect();
        assert_eq!(
            marker_decls.len(),
            2,
            "expected an anon hidden-marker decl per case, got {:?}",
            rf.surface.export_decls
        );

        let mut pi = ProjectItems::default();
        pi.extend_with(&rf.surface, env().names(), None, None);
        assert!(
            pi.modules_with_hidden_values
                .contains(&Vec::<String>::new()),
            "the anonymous-root container must be hidden: {:?}",
            pi.modules_with_hidden_values
        );
        // And, being anonymous-root, it contributes no value / case exports.
        assert!(pi.value_exports.iter().next().is_none());
        assert!(pi.case_item_ids.is_empty());
    }

    #[test]
    fn private_auto_open_module_is_counted_but_not_exportable() {
        // A `private [<AutoOpen>]` module is file-local: it is *recorded* in the
        // file's export-decl list (its `[<AutoOpen>]`/`private` bits carried) but
        // *excluded* from the cross-file `auto_open_module_paths` (F# does not
        // bring a `private` module into another file's `open` scope) — pitfall 3.
        let rf = resolve_one("[<AutoOpen>]\nmodule private M\nlet x = 1\n");
        assert!(
            rf.surface.export_decls.iter().any(|d| matches!(
                &d.kind,
                ExportDeclKind::Module {
                    header: true,
                    auto_open: true,
                    private: true,
                }
            )),
            "expected a private auto-open header decl: {:?}",
            rf.surface.export_decls
        );

        let mut pi = ProjectItems::default();
        pi.extend_with(&rf.surface, env().names(), None, None);
        assert!(
            pi.auto_open_module_paths.is_empty(),
            "a private auto-open module must not be exportable: {:?}",
            pi.auto_open_module_paths
        );

        // A *non-private* auto-open module, by contrast, is recorded and exported
        // in order.
        let rf2 = resolve_one("[<AutoOpen>]\nmodule M\nlet x = 1\n");
        assert!(
            rf2.surface.export_decls.iter().any(|d| matches!(
                &d.kind,
                ExportDeclKind::Module {
                    header: true,
                    auto_open: true,
                    private: false,
                }
            )),
            "expected a non-private auto-open header decl: {:?}",
            rf2.surface.export_decls
        );
        let mut pi2 = ProjectItems::default();
        pi2.extend_with(&rf2.surface, env().names(), None, None);
        assert_eq!(pi2.auto_open_module_paths, vec![(segs(&["M"]), 0)]);
    }

    #[test]
    fn nameless_recovered_type_does_not_shadow_its_container() {
        // A nameless recovered type (`type = int`, `type exception`) has an empty
        // `long_id`; the legacy name-shadow writer skips empty segments, so the
        // decl derivation must not append a `Type` shadow at the *container* path —
        // else folding would add `M` to `nested_module_paths` and spuriously defer
        // later-file assembly references rooted there (codex fuzz find).
        for src in ["module M\ntype exception\n", "module M\ntype = int\n"] {
            let rf = resolve_lenient(src);
            assert!(
                rf.surface
                    .export_decls
                    .iter()
                    .all(|d| !matches!(d.kind, ExportDeclKind::Type { .. })),
                "a nameless type must contribute no Type decl for {src:?}: {:?}",
                rf.surface.export_decls
            );
            let mut pi = ProjectItems::default();
            let names = env().names();
            pi.extend_with(&rf.surface, names, None, None);
            assert!(
                !pi.nested_module_paths.contains_path(names, &segs(&["M"])),
                "nameless type spuriously shadowed its container for {src:?}"
            );
        }
    }

    #[test]
    fn dotted_module_header_records_namespace_ancestors() {
        // `module A.B.C` makes the *ancestor* prefixes `A` and `A.B` namespaces
        // (the `ns_upto = len - 1` bound, pitfall 4) — the final segment `C` is
        // the module itself, not a namespace.
        let rf = resolve_one("module A.B.C\nlet x = 1\n");
        assert_eq!(
            rf.namespace_paths(),
            &[segs(&["A"]), segs(&["A", "B"])],
            "dotted module header must record ancestor namespace prefixes"
        );

        let mut pi = ProjectItems::default();
        let names = env().names();
        pi.extend_with(&rf.surface, names, None, None);
        assert!(pi.is_namespace(&segs(&["A"])));
        assert!(pi.is_namespace(&segs(&["A", "B"])));
        assert!(
            !pi.is_namespace(&segs(&["A", "B", "C"])),
            "the final module segment is not a namespace"
        );
        // The full path is the module header, not a namespace.
        let path = segs(&["A", "B", "C"]);
        assert!(pi.is_exact_project_module(names, crate::names::PathKey::of(names, &path)));
    }
}

/// The first name written in the path of a use, [`written_heads`] found.
#[derive(Clone)]
struct WrittenHead {
    /// That name, or `None` for a path rooted at `global`, which no `open`
    /// reaches ([`split_root`](rooting::split_root)).
    name: Option<String>,
    /// Whether the use is that name itself.
    first: bool,
    /// Whether the path is that one name.
    single: bool,
    /// Whether the path is written where F# reads a type.
    in_type: bool,
}

/// The [`WrittenHead`] of each identifier of a long identifier at or after
/// `from`, by where it starts: one pass over the tree.
fn written_heads(root: &SyntaxNode, from: TextSize) -> crate::hash::HashMap<TextSize, WrittenHead> {
    let mut out = crate::hash::HashMap::default();
    for li in root
        .descendants()
        .filter(|n| n.text_range().end() > from)
        .filter_map(borzoi_cst::syntax::LongIdent::cast)
    {
        let idents: Vec<_> = li.idents().collect();
        let in_type = li
            .syntax()
            .parent()
            .is_some_and(|p| p.kind() == SyntaxKind::LONG_IDENT_TYPE);
        let name = match rooting::split_root(&idents) {
            Ok((rooting::Rooting::Relative, [head, ..])) => Some(id_text(head).to_string()),
            _ => None,
        };
        for (i, ident) in idents.iter().enumerate() {
            out.insert(
                ident.fcs_range().start(),
                WrittenHead {
                    name: name.clone(),
                    first: i == 0,
                    single: idents.len() == 1,
                    in_type,
                },
            );
        }
    }
    out
}
