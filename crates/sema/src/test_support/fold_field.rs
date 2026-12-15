//! The incremental fold with one [`FoldField`] left out of its reuse
//! comparison.
//!
//! The incremental fold reuses the files after a rebuilt one while the
//! rebuilt file's contribution agrees with its previous one on every
//! [`FoldField`] ([`crate::resolve_project_files_prefix_incremental`]).
//! [`resolve_project_files_prefix_incremental_all_but`] is that fold with one
//! field left out of the comparison, so a test can measure whether its
//! incremental ≡ batch properties see that field: a property that fails under
//! the fold that leaves the field out observes it
//! (`tests/all/fold_field_census.rs`).
//!
//! The field left out is an argument of the one fold it is passed to, so no
//! other fold, in this test or another on the same process, compares less.

pub use crate::resolve::{FoldField, resolve_project_files_prefix_incremental_all_but};
