//! The other half of the `surface-reference` check: private cases of a library
//! ([`OpenScope::private_cases`](super::open_scope::OpenScope::private_cases))
//! only take answers away.
//!
//! Every [`resolve_file`](super::resolve_file) in which an `open` brought one in
//! walks the file again as if there were none, and panics unless the two differ
//! only in names whose answer became a [`Resolution::Deferred`].

use std::cell::Cell;

use borzoi_cst::syntax::{AstNode, ImplFile};

use super::model::{DeclineCause, DeferredReason, ProjectItems, Resolution, ResolvedFile};
use super::{Walk, walk_file};
use crate::AssemblyEnv;
use crate::recovery::SyntaxRecovery;

thread_local! {
    /// A walk on this thread takes no note of private cases.
    static IGNORED: Cell<bool> = const { Cell::new(false) };
    /// A walk on this thread has taken note of one since this was last cleared.
    static SEEN: Cell<bool> = const { Cell::new(false) };
}

/// Whether the walk is to take note of a private case that it met.
pub(super) fn takes_note() -> bool {
    let ignored = IGNORED.get();
    SEEN.set(SEEN.get() || !ignored);
    !ignored
}

/// Run `f` with every walk on this thread taking no note of private cases.
pub(crate) fn ignoring<T>(f: impl FnOnce() -> T) -> T {
    /// Puts the setting back when `f` panics too.
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            IGNORED.set(self.0);
        }
    }
    let _restore = Restore(IGNORED.replace(true));
    f()
}

/// Forget what earlier walks on this thread met.
pub(super) fn start_file() {
    SEEN.set(false);
}

/// Panic unless `full`, the walk of `file` since [`start_file`], is the walk
/// that takes no note of private cases with some answers withdrawn.
pub(super) fn assert_only_withholds(
    file: &ImplFile,
    preceding: &ProjectItems,
    assemblies: &AssemblyEnv,
    recovery: &SyntaxRecovery,
    full: &ResolvedFile,
) {
    if !SEEN.replace(false) {
        return;
    }
    let without = ignoring(|| walk_file(file, preceding, assemblies, recovery, Walk::Full));
    let mut differences = Vec::new();
    // Withdraw the same answers from the other walk. Then nothing may differ, in
    // any field.
    let mut withdrawn = without.clone();
    for (range, res) in &full.resolutions {
        let Some(before) = without
            .resolutions
            .get(range)
            .filter(|before| *before != res)
        else {
            continue;
        };
        let answered = !matches!(before, Resolution::Deferred(_) | Resolution::Unresolved);
        let site = full.decline_sites.get(range);
        if answered
            && *res == Resolution::Deferred(DeferredReason::UnboundName)
            && let Some(site) = site
        {
            withdrawn.resolutions.insert(*range, *res);
            if site.cause == DeclineCause::BehindPrivateCase {
                withdrawn.decline_sites.insert(*range, *site);
            }
        } else {
            differences.push(format!("{range:?}: {before:?} became {res:?} ({site:?})"));
        }
    }
    if withdrawn == *full {
        return;
    }
    let text = file.syntax().text().to_string();
    let head: String = text.chars().take(400).collect();
    panic!(
        "private cases do more than withdraw answers: {differences:#?}, and equal but for \
         those: {}\nfile ({} bytes) begins:\n{head}",
        differences.is_empty(),
        text.len()
    );
}
