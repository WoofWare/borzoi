//! Read the types and members that a .NET assembly declares, with their F# names
//! and signatures. The reader works directly on the bytes of a DLL or EXE.
//!
//! For example, suppose you want to list the methods declared on `System.String`.
//! Read the `System.Runtime.dll` that the project references. A reference assembly
//! and the copy installed with the runtime can expose different overloads.
//!
//! ```no_run
//! use borzoi_assembly::{Ecma335Assembly, EcmaView, Member};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let bytes = std::fs::read("System.Runtime.dll")?;
//! let assembly = Ecma335Assembly::parse(&bytes)?;
//! let (types, skips) = assembly.enumerate_type_defs_with_skips()?;
//! for skipped in &skips.dropped_types {
//!     eprintln!("Skipped {} because {}", skipped.name, skipped.reason);
//! }
//! for ty in &types {
//!     if ty.namespace == ["System"] && ty.name == "String" {
//!         for member in &ty.members {
//!             if let Member::Method(method) = member {
//!                 println!("{}", method.name);
//!             }
//!         }
//!         for skipped in &ty.skipped_members {
//!             eprintln!("Skipped member {skipped:?}");
//!         }
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! Each overload has its own entry. An inherited method such as `Object.GetType`
//! appears on the type that declares it, so you won't find it on `String`.
//!
//! Use [`EcmaView::existence_index`] to check whether a name could occur in the
//! assembly, including declarations the reader omits from the list above. Use
//! [`display`] to render F# signatures, [`doc_id`] to look up XML documentation
//! and [`pdb`] to find the source files for a build.
//!
//! The `serde` feature lets you save and reload the type information. The
//! `test-support` feature adds helpers for comparing results with the F# compiler
//! and for testing how the reader handles modified assemblies.

pub mod display;
pub mod doc_id;
mod ecma335_assembly;
mod error;
pub mod existence;
pub mod friends;
pub mod fsharp_pickle;
mod fsharp_pickle_merge;
mod fsharp_resource;
mod model;
#[cfg(feature = "test-support")]
pub mod modifier_metamorphic;
pub mod op_name;
pub mod pdb;
mod pickle_join;
mod reader;
pub mod shape;
#[cfg(feature = "test-support")]
pub mod shape_metamorphic;
#[cfg(feature = "test-support")]
pub mod test_support;
mod view;

pub use display::{
    SignatureUnknown, TyparScope, format_entity_header, format_fsharp_name, format_member,
    format_member_untyped, format_nullable_type, format_type, fsharp_alias, join_quoted,
};
pub use ecma335_assembly::Ecma335Assembly;
pub use error::ImportError;
pub use existence::{
    ExistenceIndex, ExtensionRow, IlTypeRow, IlVisibility, IndexLayer, PickleLayer,
    PickledEntityKind, PickledEntityRow,
};
pub use friends::{FriendEntry, FriendOnly, FriendOnlyNames, Friends};
pub use fsharp_pickle::{CcuRef, PickledCcu, PickledHeader, PickledNleRef, unpickle_signature};
pub use fsharp_pickle_merge::{ModuleMemberTarget, ModuleMemberVal, collect_module_member_targets};
pub use model::{
    AbbreviationTarget, Access, AccessorSlot, ArgGroup, ArgGroups, AssemblyIdentity,
    AssemblyProjectionSkips, Augmentation, CaseFields, CompilerFeatureRequired, CompilerMessage,
    ConstantValue, CurriedArg, CurriedArgs, CustomAttr, CustomOperation, CustomOperationName,
    DeclaredSignature, DefaultMember, Entity, EntityKind, EqualityComparison, Event, Experimental,
    FSharpConstraints, Field, FsharpOverlayKind, FsharpSourceRange, ImplementedMember,
    IndexParameter, InterfaceMemberImpl, Member, MemberMeasures, MethodLike, MethodSignature,
    ModuleValue, NamedTypeHead, Nullability, NullableType, Obsolete, ParamDefault, Parameter,
    Primitive, Property, ReadValFacts, SkippedFsharpOverlay, SkippedMember, SkippedProjectionItem,
    SplitParams, TypeForwarder, TypeParameter, TypeRef, UnclassifiedMethodImpl, UnionCase,
    UnionCaseMaker, UnionCases, ValFacts, ValMeasures, Variance, Version,
};
pub use pickle_join::{JoinCensus, JoinVerdict};
pub use view::{EcmaView, FSharpResource, ResourceKind};

/// Fails, naming the file, if the temporary directory this run's test trees
/// are made in has a `temp_root::SEARCHED_NAMES` entry in or above it. An
/// unfiltered `cargo test -p` runs this library's unit tests first; the
/// harness's `temp_root` states what is and is not claimed (#1193).
#[cfg(test)]
#[test]
fn temp_root_holds_no_searched_file() {
    borzoi_oracle_harness::temp_root::assert_clean();
}
