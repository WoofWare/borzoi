//! Check which parts of the tree a test exercises. Enable `accessor-trace`
//! to use this module.
//!
//! * [`record`] lists the typed accessors a computation calls. For example,
//!   use it to check that tests comparing trees with the F# compiler read
//!   the same fields as the code under test.
//! * [`audit`] checks a walk that must account for every child of a node.
//!   Typed accessors can skip children of other kinds. For each node you
//!   inspect, call its `view()` method to classify every non-trivia child
//!   and handle any unexpected child. When the walk finishes, check that
//!   [`Audit::unaccounted`] is empty.
//!
//! * [`raw_reads`] checks the opposite: that a computation learns about the
//!   tree from typed accessors alone.
//!
//! They observe only calls on the current thread while the
//! closure runs. Wrap the entire walk, including any lazy iteration.
//! Parsing a new file inside the closure runs outside the audit.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};

use super::{SyntaxKind, SyntaxNode, TextRange};

#[derive(Default)]
struct State {
    /// How many accessor calls are open on this thread.
    depth: u32,
    /// How many [`Traced`] iterators are taking a step on this thread.
    stepping: u32,
    /// The accessors read at depth 0 while a [`record`] runs.
    log: Option<BTreeSet<&'static str>>,
    /// The nodes read and classified while an [`audit`] runs.
    audit: Option<Audit>,
    /// What was read past the accessors while a [`raw_reads`] runs.
    raw: Option<BTreeSet<RawRead>>,
    /// How many views are classifying on this thread: their own child-list
    /// reads are no walk's.
    viewing: u32,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Keeps the current accessor open until the guard is dropped.
pub struct Guard(());

/// Start a call to the accessor named `Type::method`. Keep the guard
/// for the duration of the call so nested accessors count as part of it.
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

/// Return the result of `f` and the names of the accessors it called
/// directly. An accessor called by another accessor is omitted. A
/// nested call to `record` keeps its own list.
pub fn record<R>(f: impl FnOnce() -> R) -> (R, BTreeSet<&'static str>) {
    let outer = STATE.with(|s| s.borrow_mut().log.replace(BTreeSet::new()));
    let guard = Recording { outer };
    let result = f();
    let read = STATE.with(|s| s.borrow_mut().log.take().unwrap_or_default());
    drop(guard);
    (result, read)
}

/// A read of the tree that no typed accessor made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RawRead {
    /// The children of a node of this kind, or a step from one of them to another.
    Children(SyntaxKind),
    /// A whole subtree, or a search or a step across the tree.
    Subtree,
    /// Where a node or a token is: its range, its place among its siblings, or
    /// its parent.
    Place,
    /// The kind of a token. An accessor that answers with a token gives its text
    /// alone to the syntax wire.
    TokenKind,
}

/// Restores the enclosing log when a [`raw_reads`] ends, including by unwinding.
struct RawReading {
    outer: Option<BTreeSet<RawRead>>,
}

impl Drop for RawReading {
    fn drop(&mut self) {
        let outer = self.outer.take();
        STATE.with(|s| s.borrow_mut().raw = outer);
    }
}

/// Return the result of `f` and every read of a tree that it made itself, and
/// not through a typed accessor. A nested call keeps its own list.
pub fn raw_reads<R>(f: impl FnOnce() -> R) -> (R, BTreeSet<RawRead>) {
    let outer = STATE.with(|s| s.borrow_mut().raw.replace(BTreeSet::new()));
    let guard = RawReading { outer };
    let result = f();
    let read = STATE.with(|s| s.borrow_mut().raw.take().unwrap_or_default());
    drop(guard);
    (result, read)
}

/// The iterator that an accessor returns. What it reads, it reads for the accessor,
/// though its steps come after the accessor's call.
pub(crate) struct Traced<I>(I);

pub(crate) fn traced<I: Iterator>(iterator: I) -> Traced<I> {
    Traced(iterator)
}

/// Keeps a step of a [`Traced`] open until it is dropped.
struct Stepping;

impl Drop for Stepping {
    fn drop(&mut self) {
        STATE.with(|s| s.borrow_mut().stepping -= 1);
    }
}

impl<I: Iterator> Iterator for Traced<I> {
    type Item = I::Item;

    fn next(&mut self) -> Option<I::Item> {
        STATE.with(|s| s.borrow_mut().stepping += 1);
        let _step = Stepping;
        self.0.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

/// Note a read, while a [`raw_reads`] runs and no accessor is making it.
fn raw_read(read: impl FnOnce() -> RawRead) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.depth == 0
            && s.stepping == 0
            && let Some(raw) = s.raw.as_mut()
        {
            raw.insert(read());
        }
    });
}

/// Which nodes a walk inspected and whether it checked all their children.
#[derive(Default)]
pub struct Audit {
    /// Nodes whose child lists the walk read outside a `view()` call.
    /// Stepping to a sibling reads the parent's child list.
    pub read: HashSet<SyntaxNode>,
    /// Nodes where `view()` recognised every non-trivia child.
    pub classified: HashSet<SyntaxNode>,
    /// Nodes where `view()` found an unexpected child.
    pub refused: HashSet<SyntaxNode>,
}

impl Audit {
    /// List nodes whose children the walk read without a successful call
    /// to `view()`. Each entry gives the node's kind and range, in source order.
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

/// Return the result of `f` and a record of its child and sibling
/// lookups. Nested audits report their own lookups separately.
///
/// # Panics
///
/// While an audit runs, operations that can read many child lists at once
/// panic. These include walking or reading the text of a whole subtree,
/// searching by position, and finding the first, last or adjacent token
/// across nodes. Do those scans outside the audit.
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
    raw_read(|| RawRead::Children(node.kind()));
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.viewing == 0
            && let Some(audit) = s.audit.as_mut()
        {
            audit.read.insert(node.clone());
        }
    });
}

/// The kind of a token is being read.
#[inline]
pub(crate) fn token_kind_read() {
    raw_read(|| RawRead::TokenKind);
}

/// The place of a node or a token is being read.
pub(crate) fn place_read() {
    raw_read(|| RawRead::Place);
}

/// Whether an [`audit`] or a [`raw_reads`] is running on this thread, so that a step of a
/// children iterator has to be reported.
pub(crate) fn watching() -> bool {
    STATE.with(|s| s.borrow().raw.is_some()) || auditing()
}

/// Whether an [`audit`] is running on this thread and no view is
/// classifying: whether a child-list read now is a walk's.
pub(crate) fn auditing() -> bool {
    STATE.with(|s| {
        let s = s.borrow();
        s.audit.is_some() && s.viewing == 0
    })
}

/// A subtree is being walked, or searched by position or for its first or
/// last token, or a token's neighbour found across the tree. Such a read
/// passes over child lists the audit cannot name one by one, and a search
/// that stops early does not visit them all, so it is refused, loudly, while
/// an [`audit`] runs: a walk under audit makes whole-file scans outside it.
pub(crate) fn subtree_read(what: &str) {
    raw_read(|| RawRead::Subtree);
    assert!(
        !auditing(),
        "{what} during an audit, which holds every child list read to a whole view"
    );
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

/// `node`'s view ran, classifying every child (`whole`) or refusing one.
/// Only a walk calls a view: no accessor does
/// (`accessor_audit::no_accessor_calls_a_view`), so an accessor never hands
/// the walk a view's credit with only some of its children.
pub(crate) fn view_ran(node: &SyntaxNode, whole: bool) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(audit) = s.audit.as_mut() {
            if whole {
                audit.classified.insert(node.clone());
            } else {
                audit.refused.insert(node.clone());
            }
        }
    });
}
