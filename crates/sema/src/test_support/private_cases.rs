//! What a library's private union cases change, for a test that resolves and
//! infers with and without them.

use crate::InferredFile;

/// Run `f` with every walk on this thread as if no library had a private case.
pub fn ignoring<T>(f: impl FnOnce() -> T) -> T {
    crate::resolve::private_case_reference::ignoring(f)
}

/// Each type and member that `with` infers and `without`, the inference of the
/// same file without private cases, doesn't or infers otherwise.
pub fn inferred_otherwise(with: &InferredFile, without: &InferredFile) -> Vec<String> {
    with.not_in(without)
}
