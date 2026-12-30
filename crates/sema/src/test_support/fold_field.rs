//! Check whether tests would catch incorrect reuse after an edit.
//!
//! [`resolve_project_files_prefix_incremental_all_but`] ignores one
//! [`FoldField`] when deciding whether to reuse a file's results. If the
//! incremental result then differs from a full run, the comparison test can
//! detect mistakes involving that field. The omission affects only that call.

pub use crate::resolve::{FoldField, resolve_project_files_prefix_incremental_all_but};
