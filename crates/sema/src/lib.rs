//! `borzoi-sema` — semantic analysis (name resolution and type inference)
//! over the [`borzoi_cst`] AST.
//!
//! The crate is built incrementally; see `docs/type-checker-plan.md` for the
//! overall design and `docs/completed/sema-phase1-impl-plan.md` for the
//! finished phase 1 plan.
//!
//! The definition model ([`Def`], [`DefKind`]) and pure pattern *binder
//! extraction* ([`pattern_names`]) provide the name occurrences a pattern
//! contributes. On top of
//! them, [`resolve_file`] builds a position-ordered scope tree from a parsed
//! file and resolves every name *use* the current parser subset can express to
//! its defining binder, returning a [`ResolvedFile`]. [`resolve_project`] folds
//! [`resolve_file`] over the files in Compile order, threading each file's
//! exports forward so a later file's module-qualified reference (`Shared.foo`)
//! resolves to the earlier file's binder; it returns a [`ResolvedProject`].
//! Resolution is differentially tested against FCS (`crates/sema/tests/`).
//!
//! [`AssemblyEnv`] is the complementary environment for names that resolve into
//! *referenced assemblies*: a flattened, name-indexed view over the
//! [`borzoi_assembly`] entity model ([`EntityHandle`] / [`MemberIndex`]).
//! [`resolve_file`] consults it to resolve a fully-qualified path
//! (`System.Console.WriteLine`) to the referenced [`Resolution::Entity`] /
//! [`Resolution::Member`].
//!
//! Type inference runs on top of resolution (Phase 3 of the plan).
//! [`infer_file`] infers one resolved file; [`infer_project()`] folds it over
//! the Compile order, so a use of an earlier file's top-level value gets the
//! type that file published, returning an [`InferredProject`]. Each
//! [`InferredFile`] holds only the [`Ty`]s it is certain of: expressions',
//! binders', and receivers' at a member access, plus the member each
//! resolved member access names. The LSP serves these as hover types,
//! go-to-definition on members and dot-completion. Everything else defers
//! with a recorded reason ([`Incomplete`], [`PrecedingGap`]), the same
//! say-nothing-when-unsure contract resolution uses. It too is differentially
//! tested against FCS. Under the hood the `unify` module's [`ena`]-backed
//! union-find substrate unifies each equality as the walk generates it.

mod assembly_env;
mod binders;
mod def;
mod diagnostics;
mod fcs_range;
pub mod fold_counts;
mod function_ty;
pub mod hash;
mod infer;
mod infer_project;
mod match_reach;
mod member_ty;
mod names;
mod node_span;
mod overload;
mod qnof;
mod recovery;
mod resolve;
#[cfg(feature = "test-support")]
pub mod test_support;
mod ty;
mod unify;

pub use assembly_env::{
    AbbreviationVisibility, AssemblyEnv, AssemblyProjectionInput, EntityHandle, ExistenceInput,
    ExtensionMembers, IlTypeDefinition, MemberIndex, OpenFoldName, OpenFoldSpace, OpenFoldSurface,
    OpenFoldTarget, StaticLookup, UnionCaseIndex, ValueSurface, fsharp_core_intrinsic_tycons,
};
pub use binders::{BinderRole, PatternName, pattern_names};
pub use def::{Def, DefId, DefKind, DefSpace, SemanticClass};
pub use diagnostics::{SemaDiagnostic, SemaDiagnosticKind};
pub use fcs_range::FcsRange;
pub use function_ty::FunctionTyGap;
pub use infer::{
    BuiltinGap, ConstraintGap, GateInput, Incomplete, InferredFile, OperatorGap, infer_file,
    infer_named_file,
};
pub use infer_project::{
    InferredProject, PrecedingGap, PrecedingTypes, infer_project, infer_project_reusing,
    infer_project_reusing_with_reuse,
};
pub use overload::{ArityWindow, arity_window};
pub use qnof::{QualifiedNameOfFile, qualified_names};
pub use recovery::SyntaxRecovery;
pub use resolve::{
    ActivePatternShape, CaseKind, DeclineCause, DeclineSite, DeclineTier, DeferredReason,
    ExportedItem, ExportedItems, ExtensionNames, FieldLabel, FileSurface, ItemId, NamesUnknowable,
    OpaqueRegion, OpenOpacity, OpenTrace, ProjectFile, ProjectItems, ProjectSurfaces, Resolution,
    ResolutionTrace, ResolvedFile, ResolvedProject, SourceFile, TargetResolution, resolve_file,
    resolve_project, resolve_project_files, resolve_project_files_incremental,
    resolve_project_files_prefix, resolve_project_files_prefix_incremental,
    resolve_project_incremental, resolve_project_incremental_with_reuse, resolve_project_surfaces,
    resolve_project_surfaces_incremental, resolve_target, signature_partners, surface_file,
};
// The path-labelled fold variants exist only in profiling builds; the LSP calls
// them (in place of the prefix fold variants) to tag each file's span with its
// path.
#[cfg(feature = "otel")]
pub use resolve::{
    resolve_project_files_prefix_incremental_labeled, resolve_project_files_prefix_labeled,
};
// `TyVid` is re-exported because it appears in the public `TyKind::Var` variant;
// it is an inference-internal handle that never surfaces in `infer_file` output.
pub use ty::{
    MAX_TYPE_DEPTH, MAX_TYPE_NODES, Ty, TyKind, TyPath, TySize, TyVid, TypeBudgetExceeded,
};
pub use unify::TypeWalks;

/// The stack a thread needs to resolve and infer any tree `borzoi_cst`'s
/// parser returns, with a margin of two: on the tallest, the walks use at most
/// half of it.
///
/// Resolution and inference recurse once per level of the tree, and a stack
/// overflow aborts the process, which `catch_unwind` cannot recover. The
/// parser bounds the tree's height
/// ([`MAX_TREE_HEIGHT`](borzoi_cst::parser::MAX_TREE_HEIGHT)), and so what the
/// walks need: about 8 MiB in a debug build, whose frames are the largest, for
/// an operator chain near the bound under four hundred nested modules. That is
/// all of a platform's default main thread (8 MiB on macOS and Linux), and
/// four times a spawned thread's, so a caller that may hand the walks
/// arbitrary input runs them on a thread of this size, as the language
/// server's request loop does.
/// `tests/all/walk_stack_bound.rs` holds every repetition form of the grammar,
/// alone and under nested modules, to half of it.
pub const WALK_STACK_BYTES: usize = 32 << 20;

/// Fails, naming the file, if the temporary directory this run's test trees
/// are made in has a `temp_root::SEARCHED_NAMES` entry in or above it. An
/// unfiltered `cargo test -p` runs this library's unit tests first; the
/// harness's `temp_root` states what is and is not claimed (#1193).
#[cfg(test)]
#[test]
fn temp_root_holds_no_searched_file() {
    borzoi_oracle_harness::temp_root::assert_clean();
}
