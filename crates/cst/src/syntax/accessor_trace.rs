//! Which typed-AST accessors a computation reads (the `accessor-trace`
//! feature), and which nodes it read children of without accounting for them.
//!
//! Every public accessor in [`crate::syntax`] opens with `accessor!("Type::name")`.
//! Without the feature that expands to nothing. With it, the accessor enters a
//! per-thread [`Guard`]; while a [`record`] call is running on the thread, each
//! *outermost* accessor call is logged (an accessor that another accessor calls
//! is part of the outer one's answer, not a separate read).
//!
//! [`record`] exists for one test: the parser differential's normalised AST
//! must read every accessor that `borzoi-sema` and the LSP read, or a field a
//! consumer depends on is compared with FCS nowhere. The differential records
//! what its projection reads; a separate scan finds what the consumers call
//! (`crates/cst/tests/all/accessor_coverage.rs`).
//!
//! [`audit`] serves walks that must decline on a child they do not account for
//! (#1161). An accessor filters its node's children by kind and skips the
//! rest, so such a walk accounts for a node by reading it through its
//! exhaustive child view (`view()`), which classifies every child. The rule
//! the audit holds is bounded: **every node whose child list is read while it
//! runs must be one the walk viewed whole.** A read is any child-list or
//! sibling read of the tree's handles, wherever it happens (in an accessor's
//! body, in an iterator an accessor returned and the walk polls later, or in
//! the walk's own code), except the view's own; a sibling step reads its
//! parent's list. Such reads are [`Audit::read`]; the nodes whose view the
//! walk called and that classified every child are [`Audit::classified`], and
//! those whose view refused a child [`Audit::refused`]. A view an accessor
//! calls inside its own body counts for neither. Reading a whole subtree,
//! searching it by position or for its first or last token, or stepping
//! across the tree to a neighbouring token, reads lists the audit cannot name
//! one by one: inside an accessor during an audit it panics (none does); a
//! walk may make such a scan itself, which visits everything. The parser runs
//! outside any audit. Every navigation method of the tree's handles has its
//! role pinned, and exercised, by `crates/cst/tests/all/accessor_audit.rs`.
//! A walk is held to [`Audit::unaccounted`] being empty.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};

use super::{SyntaxKind, SyntaxNode, TextRange};

#[derive(Default)]
struct State {
    /// How many accessor calls are open on this thread.
    depth: u32,
    /// The accessors read at depth 0 while a [`record`] runs.
    log: Option<BTreeSet<&'static str>>,
    /// The nodes read and classified while an [`audit`] runs.
    audit: Option<Audit>,
    /// How many views are classifying on this thread: their own child-list
    /// reads are no walk's.
    viewing: u32,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// An open accessor call. Dropping it (on return or unwind) closes it.
pub struct Guard(());

/// Open the accessor `name` (`"Type::method"`), logging it when it is the
/// outermost open call and a [`record`] is running.
pub fn enter(name: &'static str) -> Guard {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.depth == 0
            && let Some(log) = s.log.as_mut()
        {
            log.insert(name);
        }
        s.depth += 1;
    });
    Guard(())
}

impl Drop for Guard {
    fn drop(&mut self) {
        STATE.with(|s| s.borrow_mut().depth -= 1);
    }
}

/// Restores the enclosing log when a [`record`] ends, including by unwinding.
struct Recording {
    outer: Option<BTreeSet<&'static str>>,
}

impl Drop for Recording {
    fn drop(&mut self) {
        let outer = self.outer.take();
        STATE.with(|s| s.borrow_mut().log = outer);
    }
}

/// Run `f` and return, with its result, every accessor it read directly on
/// this thread. Nested calls each see only their own reads.
pub fn record<R>(f: impl FnOnce() -> R) -> (R, BTreeSet<&'static str>) {
    let outer = STATE.with(|s| s.borrow_mut().log.replace(BTreeSet::new()));
    let guard = Recording { outer };
    let result = f();
    let read = STATE.with(|s| s.borrow_mut().log.take().unwrap_or_default());
    drop(guard);
    (result, read)
}

/// What an [`audit`] saw: the nodes whose child lists were read, and the
/// nodes whose views the walk called.
#[derive(Default)]
pub struct Audit {
    /// Every node whose child list was read, other than by its view.
    pub read: HashSet<SyntaxNode>,
    /// Every node whose view the walk called and that classified every child.
    pub classified: HashSet<SyntaxNode>,
    /// Every node whose view the walk called and that refused a child.
    pub refused: HashSet<SyntaxNode>,
}

impl Audit {
    /// The nodes whose child lists were read and that no whole view
    /// classified, each by kind and range, in source order.
    pub fn unaccounted(&self) -> Vec<(SyntaxKind, TextRange)> {
        let mut out: Vec<(SyntaxKind, TextRange)> = self
            .read
            .iter()
            .filter(|n| !self.classified.contains(n))
            .map(|n| (n.kind(), n.text_range()))
            .collect();
        out.sort_by_key(|(kind, range)| (range.start(), range.end(), *kind as u16));
        out
    }
}

/// Restores the enclosing audit when an [`audit`] ends, including by
/// unwinding.
struct Auditing {
    outer: Option<Audit>,
}

impl Drop for Auditing {
    fn drop(&mut self) {
        let outer = self.outer.take();
        STATE.with(|s| s.borrow_mut().audit = outer);
    }
}

/// Run `f` and return, with its result, what it read and classified on this
/// thread ([`Audit`]). Nested calls each see only their own.
pub fn audit<R>(f: impl FnOnce() -> R) -> (R, Audit) {
    let outer = STATE.with(|s| s.borrow_mut().audit.replace(Audit::default()));
    let guard = Auditing { outer };
    let result = f();
    let seen = STATE.with(|s| s.borrow_mut().audit.take().unwrap_or_default());
    drop(guard);
    (result, seen)
}

/// `node`'s child list is being read: a read, while an [`audit`] runs and
/// no view is classifying. Called by every child-list and sibling method of
/// the syntax tree.
pub(crate) fn children_read(node: &SyntaxNode) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.viewing == 0
            && let Some(audit) = s.audit.as_mut()
        {
            audit.read.insert(node.clone());
        }
    });
}

/// `node`'s subtree is being walked, or searched by position or for its
/// first or last token. An audit attributes reads to the nodes whose child
/// lists were read, which such a walk inside an accessor does not report one
/// by one, so an accessor that makes one while an [`audit`] runs is refused,
/// loudly. No accessor does today.
pub(crate) fn subtree_read(node: &SyntaxNode) {
    STATE.with(|s| {
        let s = s.borrow();
        assert!(
            s.depth == 0 || s.audit.is_none(),
            "an accessor walked the subtree of the `{:?}` at {:?} during an audit, which \
             attributes reads to child lists only",
            node.kind(),
            node.text_range(),
        );
    });
}

/// A token's neighbour is being found across the tree (`next_token`,
/// `prev_token`), which can leave its parent: refused inside an accessor
/// while an [`audit`] runs, as [`subtree_read`] is.
pub(crate) fn token_walk() {
    STATE.with(|s| {
        let s = s.borrow();
        assert!(
            s.depth == 0 || s.audit.is_none(),
            "an accessor stepped across the tree to a neighbouring token during an audit, \
             which attributes reads to child lists only"
        );
    });
}

/// Run `f` outside any [`audit`]: what it reads and classifies counts for
/// none. The parser runs this way, so a walk under audit that parses gets no
/// credit for the views `view-reference` checks every parse with.
pub(crate) fn outside_audit<R>(f: impl FnOnce() -> R) -> R {
    let outer = STATE.with(|s| s.borrow_mut().audit.take());
    let guard = Auditing { outer };
    let result = f();
    drop(guard);
    result
}

/// A view classifying its node: its own child-list reads are no walk's.
/// Dropping it (on return or unwind) ends the classification.
pub(crate) struct Viewing(());

/// Start a view's classification ([`Viewing`]).
pub(crate) fn viewing() -> Viewing {
    STATE.with(|s| s.borrow_mut().viewing += 1);
    Viewing(())
}

impl Drop for Viewing {
    fn drop(&mut self) {
        STATE.with(|s| s.borrow_mut().viewing -= 1);
    }
}

/// `node`'s view ran, classifying every child (`whole`) or refusing one. It
/// counts only when the walk itself called the view: one an accessor calls
/// inside its own body hands the walk only what that accessor picked.
pub(crate) fn view_ran(node: &SyntaxNode, whole: bool) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.depth == 0
            && let Some(audit) = s.audit.as_mut()
        {
            if whole {
                audit.classified.insert(node.clone());
            } else {
                audit.refused.insert(node.clone());
            }
        }
    });
}
