//! Find the declarations behind F# names and infer the types of expressions and
//! bindings in a [parsed file](borzoi_cst).
//!
//! # Analyse a single file
//!
//! Suppose you want to show the type of `answer` when a user hovers over it.
//! Keep the parser's recovery information, then resolve names before inferring
//! types. Use the same [`AssemblyEnv`] throughout, including when you display a
//! name or type.
//!
//! ```
//! use borzoi_cst::parser::parse;
//! use borzoi_cst::syntax::{AstNode, ImplFile};
//! use borzoi_sema::{
//!     AssemblyEnv, PrecedingTypes, ProjectItems, SyntaxRecovery, infer_file,
//!     resolve_file,
//! };
//!
//! let parsed = parse("module Quiz\nlet answer = 42\nlet score = answer\n");
//! let recovery = SyntaxRecovery::of(&parsed);
//! let file = ImplFile::cast(parsed.root).unwrap();
//! let env = AssemblyEnv::default();
//! let names = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
//! let types = infer_file(&file, &names, &env, &PrecedingTypes::default());
//!
//! let (_, ty) = types.def_types().iter()
//!     .find(|(id, _)| names.def(**id).spelling(&env) == "answer")
//!     .unwrap();
//! assert_eq!(ty.render_fsharp(&env), "int");
//! ```
//!
//! # Analyse a project
//!
//! Pass files in F# compilation order. For example, if `Orders.fs` uses
//! `Products.price` from `Products.fs`, put `Products.fs` first. Include each
//! signature file (`.fsi`) at its actual position in the project. Use
//! [`qualified_names`] to compute the names that pair signatures with
//! implementations.
//!
//! - To resolve names and infer types throughout the project, call [`resolve_project_files`] and [`infer_project()`].
//! - To resolve names in just one file, call [`resolve_target`]. It reads only declarations in earlier files.
//! - After an edit, [`resolve_project_files_incremental`] and [`infer_project_reusing`] can reuse work if the referenced assemblies are unchanged.
//!
//! # Reading partial results
//!
//! [`Resolution::Deferred`] means the resolver couldn't choose a declaration.
//! For example, in `s.Length` it may need the type of `s` first. Check
//! [`InferredFile::member_resolution_at`] after inference. A missing result
//! alone doesn't show that a reference is invalid.
//!
//! Use [`FcsRange::fcs_range`] for identifier tokens and [`WALK_STACK_BYTES`]
//! when choosing a thread stack for arbitrary input.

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
mod library_pattern;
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
pub use library_pattern::{LibraryPattern, PartialResult};
pub use overload::{ArityWindow, arity_window};
pub use qnof::{QualifiedNameOfFile, qualified_names};
pub use recovery::SyntaxRecovery;
pub use resolve::{
    ActivePatternShape, CaseKind, ContributorKind, DeclineCause, DeclineSite, DeferredReason,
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

/// Recommended thread stack size in bytes for name resolution and inference on
/// any tree the parser can return.
///
/// Deeply nested expressions can overflow a default thread stack and abort the
/// process. When analysing arbitrary user input, set
/// [`std::thread::Builder::stack_size`] to this value before spawning a worker.
pub const WALK_STACK_BYTES: usize = 32 << 20;

/// Check that files above the temporary directory can't affect the test
/// projects.
#[cfg(test)]
#[test]
fn temp_root_holds_no_searched_file() {
    borzoi_oracle_harness::temp_root::assert_clean();
}
