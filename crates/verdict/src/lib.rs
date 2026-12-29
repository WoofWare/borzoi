//! Distinguish a search that found no match from one that couldn't finish.
//!
//! Suppose you're looking for the definition of `length` in an F# module.
//! If you can see every declaration and none defines `length`, you can
//! look in the enclosing module. If you couldn't parse part of the inner
//! module, a definition there might hide the one you'd find outside it.
//!
//! Use [`Lookup<T, C>`](Lookup) when you want to know whether a value exists.
//! The search can return [`Found(value)`](Lookup::Found),
//! [`ProvedAbsent`](Lookup::ProvedAbsent) or [`Unknown(cause)`](Lookup::Unknown).
//! [`Lookup::or_shadowed`] only searches the enclosing scope after
//! `ProvedAbsent`.
//!
//! ```
//! use borzoi_verdict::Lookup::{self, Found, ProvedAbsent, Unknown};
//!
//! let outer = || Found("Outer.length");
//! let inner: Lookup<&str, &str> = Unknown("couldn't parse Inner.fs");
//! assert_eq!(inner.or_shadowed(outer), inner);
//!
//! let inner: Lookup<&str, &str> = ProvedAbsent;
//! assert_eq!(inner.or_shadowed(outer), Found("Outer.length"));
//! ```
//!
//! Use [`Verdict<T, C>`](Verdict) when you need a definite answer or a
//! reason why you couldn't get one. For example, if you ask for *all*
//! the names in a module, [`Certain`](Verdict::Certain) can hold an empty
//! list. Return [`Unknown`](Verdict::Unknown) if you can't tell whether
//! the list is complete.
//!
//! You can convert between `Lookup<T, C>` and `Verdict<Option<T>, C>`
//! without losing information. [`Lookup::into_verdict`] maps `ProvedAbsent`
//! to `Certain(None)`. [`Verdict::into_lookup`] converts it back.
//!
//! # Working with answers
//!
//! - Use [`Verdict::map`] or [`Lookup::map`] to transform a value, and
//!   [`Verdict::map_cause`] or [`Lookup::map_cause`] to translate a cause
//!   into the type your caller expects.
//! - Use [`Verdict::and_then`] or [`Lookup::and_then`] when the next step
//!   needs the value and might itself return `Unknown`.
//! - Use [`Verdict::zip`] for a pair of answers and [`collect`](Iterator::collect)
//!   for a sequence. If several answers are unknown, you get the first cause.
//!
//! Each operation documents its laws. The tests in `tests/laws.rs` check
//! them for every combination of values, causes and functions over a small
//! finite domain.
//!
//! # Why callers have to handle `Unknown`
//!
//! An `Option` or a `bool` alone can't tell you whether a search finished.
//! When you know a search ruled out every possible match, return
//! `Lookup::ProvedAbsent` explicitly. There is no automatic conversion from
//! `None` or `false`. Neither `Lookup` nor `Verdict` has a default. A default
//! would have to assume an answer or invent a reason for the uncertainty.
//!
//! When you receive a lookup, use `match` to decide what to do in each
//! case. Converting to `Option` or `bool`, iterating over matches or
//! supplying a fallback could silently discard the reason a search failed.
//! If callers also need a best guess, return it separately.
//!
//! ```
//! use borzoi_verdict::Lookup;
//!
//! fn definition<T, C>(answer: Lookup<T, C>) -> Result<Option<T>, C> {
//!     match answer {
//!         Lookup::Found(value) => Ok(Some(value)),
//!         Lookup::ProvedAbsent => Ok(None),
//!         Lookup::Unknown(cause) => Err(cause),
//!     }
//! }
//!
//! let absent: Lookup<u8, ()> = Lookup::ProvedAbsent;
//! assert_eq!(definition(absent), Ok(None));
//! assert_eq!(definition(Lookup::Found(5)), Ok::<_, ()>(Some(5)));
//! let unknown: Lookup<u8, _> = Lookup::Unknown("missing file");
//! assert_eq!(definition(unknown), Err("missing file"));
//! ```
//!
//! # Operations the compiler rejects
//!
//! ```compile_fail
//! // A missing value alone cannot prove absence.
//! let absent: borzoi_verdict::Lookup<u8, ()> = None::<u8>.into();
//! ```
//!
//! ```compile_fail
//! // An Option would lose the distinction between absence and uncertainty.
//! let found: Option<u8> = borzoi_verdict::Lookup::<u8, ()>::ProvedAbsent.into();
//! ```
//!
//! ```compile_fail
//! // A bool carries no explanation for an unknown answer.
//! let certain: borzoi_verdict::Verdict<(), ()> = true.into();
//! ```
//!
//! ```compile_fail
//! // A bool has only two outcomes.
//! let found: bool = borzoi_verdict::Lookup::<(), ()>::Found(()).into();
//! ```
//!
//! ```compile_fail
//! // The caller has to supply an answer or a cause.
//! let unknown: borzoi_verdict::Lookup<u8, ()> = Default::default();
//! ```
//!
//! ```compile_fail
//! // The caller has to supply an answer or a cause.
//! let unknown: borzoi_verdict::Verdict<u8, ()> = Default::default();
//! ```
//!
//! ```compile_fail
//! // Iteration would yield nothing for both ProvedAbsent and Unknown.
//! for _ in borzoi_verdict::Lookup::<u8, ()>::Found(1) {}
//! ```
//!
//! ```compile_fail
//! // Iteration would discard the cause of an unknown verdict.
//! for _ in borzoi_verdict::Verdict::<u8, ()>::Certain(1) {}
//! ```
//!
//! ```compile_fail
//! // is_found would have to give a yes or no answer even for Unknown.
//! let found = borzoi_verdict::Lookup::<u8, ()>::Found(1).is_found();
//! ```
//!
//! ```compile_fail
//! // ok would have to collapse three outcomes into two.
//! let found = borzoi_verdict::Lookup::<u8, ()>::Found(1).ok();
//! ```
//!
//! ```compile_fail
//! // A fallback value could hide an incomplete search.
//! let found = borzoi_verdict::Lookup::<u8, ()>::Found(1).unwrap_or(0);
//! ```
//!
//! ```compile_fail
//! // A second verdict cannot settle an unknown first verdict.
//! use borzoi_verdict::Verdict;
//! let guess = Verdict::<u8, ()>::Unknown(()).or(Verdict::Certain(1));
//! ```

#![no_std]
#![forbid(unsafe_code)]

/// A definite answer or the reason you couldn't determine it.
///
/// Use [`Lookup`] if you need to distinguish a missing value from an
/// incomplete search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Verdict<T, C> {
    /// The answer is known, even if it's an empty collection.
    Certain(T),
    /// The answer is unknown for this reason.
    Unknown(C),
}

/// The result of searching for a value when the search can be incomplete.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lookup<T, C> {
    /// The search found this value.
    Found(T),
    /// The search ruled out every possible match.
    ProvedAbsent,
    /// The search couldn't tell whether a match exists. The cause explains why.
    Unknown(C),
}

impl<T, C> Verdict<T, C> {
    /// Applies `f` to a `Certain` value and leaves `Unknown` unchanged.
    ///
    /// # Laws
    ///
    /// `v.map(|x| x) == v`, and `v.map(f).map(g) == v.map(|x| g(f(x)))`.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Verdict<U, C> {
        match self {
            Verdict::Certain(value) => Verdict::Certain(f(value)),
            Verdict::Unknown(cause) => Verdict::Unknown(cause),
        }
    }

    /// Applies `f` to the cause of an `Unknown` and leaves `Certain` unchanged.
    ///
    /// # Laws
    ///
    /// `v.map_cause(|c| c) == v`, and
    /// `v.map_cause(f).map_cause(g) == v.map_cause(|c| g(f(c)))`.
    pub fn map_cause<D>(self, f: impl FnOnce(C) -> D) -> Verdict<T, D> {
        match self {
            Verdict::Certain(value) => Verdict::Certain(value),
            Verdict::Unknown(cause) => Verdict::Unknown(f(cause)),
        }
    }

    /// Calls `f` with the value in `Certain` and returns its verdict.
    /// For `Unknown`, returns the same cause without calling `f`.
    ///
    /// # Laws
    ///
    /// `Certain(x).and_then(f) == f(x)`, `v.and_then(Certain) == v`,
    /// `v.and_then(f).and_then(g) == v.and_then(|x| f(x).and_then(g))`, and
    /// `Unknown(c).and_then(f) == Unknown(c)`.
    pub fn and_then<U>(self, f: impl FnOnce(T) -> Verdict<U, C>) -> Verdict<U, C> {
        match self {
            Verdict::Certain(value) => f(value),
            Verdict::Unknown(cause) => Verdict::Unknown(cause),
        }
    }

    /// Pairs the values if both verdicts are `Certain`. If either is
    /// `Unknown`, returns the first `Unknown` from left to right.
    ///
    /// ```
    /// use borzoi_verdict::Verdict;
    ///
    /// let first: Verdict<u8, _> = Verdict::Unknown("missing file");
    /// let second = Verdict::Certain(1);
    /// assert_eq!(first.zip(second), Verdict::Unknown("missing file"));
    /// ```
    ///
    /// # Laws
    ///
    /// `v.zip(w) == v.and_then(|x| w.map(|y| (x, y)))`. Grouping three
    /// verdicts either way only changes how the tuples nest.
    pub fn zip<U>(self, other: Verdict<U, C>) -> Verdict<(T, U), C> {
        match (self, other) {
            (Verdict::Certain(left), Verdict::Certain(right)) => Verdict::Certain((left, right)),
            (Verdict::Unknown(cause), _) | (Verdict::Certain(_), Verdict::Unknown(cause)) => {
                Verdict::Unknown(cause)
            }
        }
    }

    /// Borrows the value or cause so you can keep using this verdict.
    pub fn as_ref(&self) -> Verdict<&T, &C> {
        match self {
            Verdict::Certain(value) => Verdict::Certain(value),
            Verdict::Unknown(cause) => Verdict::Unknown(cause),
        }
    }
}

impl<T, C> Verdict<Option<T>, C> {
    /// Converts `Certain(Some(x))` to `Found(x)` and `Certain(None)` to
    /// `ProvedAbsent`. An `Unknown` keeps its cause.
    ///
    /// # Law
    ///
    /// `v.into_lookup().into_verdict() == v`.
    pub fn into_lookup(self) -> Lookup<T, C> {
        match self {
            Verdict::Certain(Some(value)) => Lookup::Found(value),
            Verdict::Certain(None) => Lookup::ProvedAbsent,
            Verdict::Unknown(cause) => Lookup::Unknown(cause),
        }
    }
}

/// Collects the values if every verdict is `Certain`. Otherwise returns
/// the first `Unknown`, even if the collection stopped reading earlier.
///
/// For example, collecting into an `Option<Vec<_>>` usually stops at the
/// first `None`. A later `Unknown` still determines the verdict here.
///
/// ```
/// use borzoi_verdict::Verdict::{self, Certain, Unknown};
///
/// let answers = [Certain(Some(1)), Certain(None), Unknown("missing file")];
/// let result: Verdict<Option<Vec<_>>, _> = answers.into_iter().collect();
/// assert_eq!(result, Unknown("missing file"));
/// ```
///
/// # Laws
///
/// The source iterator is polled through the first `Unknown` or the first
/// `None` returned by `next()`, whichever comes first. The collection sees
/// no further values even if it calls `next()` again.
///
/// While there are still verdicts to check, the collection sees a size hint
/// with the source's upper bound and a lower bound of zero. Even the next
/// verdict could be `Unknown`. After either stopping condition, the hint is
/// `(0, Some(0))`.
///
/// If every verdict is `Certain`, the result is `Certain` of whatever `V`
/// collects under these size hints. For a `Vec`, this gives the same answer
/// as starting with `Certain(Vec::new())` and using [`Verdict::zip`] to
/// append one value at a time.
impl<T, C, V: FromIterator<T>> FromIterator<Verdict<T, C>> for Verdict<V, C> {
    fn from_iter<I: IntoIterator<Item = Verdict<T, C>>>(iter: I) -> Self {
        let mut source = UntilUnknown {
            source: iter.into_iter(),
            state: Reading::Values,
        };
        let values: V = (&mut source).collect();
        // A collection such as Option<Vec<_>> can stop at the first None.
        // Check the remaining verdicts for an Unknown before returning it.
        while let Reading::Values = source.state {
            source.next();
        }
        match source.state {
            Reading::Unknown(cause) => Verdict::Unknown(cause),
            Reading::Values | Reading::Ended => Verdict::Certain(values),
        }
    }
}

/// How far [`UntilUnknown`] has read its source.
enum Reading<C> {
    /// All verdicts so far were certain. Keep reading.
    Values,
    /// The source ended without an unknown verdict.
    Ended,
    /// Stop reading and return this cause.
    Unknown(C),
}

/// Yields the values in consecutive `Certain` verdicts. Stops permanently
/// at the first `Unknown` or the first end of the source.
struct UntilUnknown<I, C> {
    source: I,
    state: Reading<C>,
}

impl<T, C, I: Iterator<Item = Verdict<T, C>>> Iterator for UntilUnknown<I, C> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        if !matches!(self.state, Reading::Values) {
            return None;
        }
        match self.source.next() {
            Some(Verdict::Certain(value)) => Some(value),
            Some(Verdict::Unknown(cause)) => {
                self.state = Reading::Unknown(cause);
                None
            }
            None => {
                self.state = Reading::Ended;
                None
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self.state {
            Reading::Values => (0, self.source.size_hint().1),
            Reading::Ended | Reading::Unknown(_) => (0, Some(0)),
        }
    }
}

impl<T, C> Lookup<T, C> {
    /// Applies `f` to the value in `Found`. Leaves `ProvedAbsent` and
    /// `Unknown` unchanged.
    ///
    /// # Laws
    ///
    /// `l.map(|x| x) == l`, and `l.map(f).map(g) == l.map(|x| g(f(x)))`.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Lookup<U, C> {
        match self {
            Lookup::Found(value) => Lookup::Found(f(value)),
            Lookup::ProvedAbsent => Lookup::ProvedAbsent,
            Lookup::Unknown(cause) => Lookup::Unknown(cause),
        }
    }

    /// Applies `f` to the cause of an `Unknown`. Leaves `Found` and
    /// `ProvedAbsent` unchanged.
    ///
    /// # Laws
    ///
    /// `l.map_cause(|c| c) == l`, and
    /// `l.map_cause(f).map_cause(g) == l.map_cause(|c| g(f(c)))`.
    pub fn map_cause<D>(self, f: impl FnOnce(C) -> D) -> Lookup<T, D> {
        match self {
            Lookup::Found(value) => Lookup::Found(value),
            Lookup::ProvedAbsent => Lookup::ProvedAbsent,
            Lookup::Unknown(cause) => Lookup::Unknown(f(cause)),
        }
    }

    /// Calls `f` with the value in `Found` and returns its lookup result.
    /// For `ProvedAbsent` or `Unknown`, returns the same result without
    /// calling `f`.
    ///
    /// # Laws
    ///
    /// `Found(x).and_then(f) == f(x)`, `l.and_then(Found) == l`,
    /// `l.and_then(f).and_then(g) == l.and_then(|x| f(x).and_then(g))`,
    /// `ProvedAbsent.and_then(f) == ProvedAbsent`, and
    /// `Unknown(c).and_then(f) == Unknown(c)`.
    pub fn and_then<U>(self, f: impl FnOnce(T) -> Lookup<U, C>) -> Lookup<U, C> {
        match self {
            Lookup::Found(value) => f(value),
            Lookup::ProvedAbsent => Lookup::ProvedAbsent,
            Lookup::Unknown(cause) => Lookup::Unknown(cause),
        }
    }

    /// Searches the outer scope only if the inner search returned
    /// `ProvedAbsent`. Returns `Found` or `Unknown` without calling `outer`.
    ///
    /// Suppose an outer module defines `length`. If you couldn't read all
    /// the declarations in an inner module, it might define its own `length`.
    /// Returning the outer definition could send the caller to the wrong one.
    ///
    /// # Laws
    ///
    /// Searching an empty scope on either side leaves the result unchanged.
    /// `ProvedAbsent.or_shadowed(|| l) == l == l.or_shadowed(|| ProvedAbsent)`.
    /// A `Found` or `Unknown` on the left always wins. When searching three
    /// scopes in order, grouping the searches either way gives the same result.
    pub fn or_shadowed(self, outer: impl FnOnce() -> Lookup<T, C>) -> Lookup<T, C> {
        match self {
            Lookup::Found(value) => Lookup::Found(value),
            Lookup::ProvedAbsent => outer(),
            Lookup::Unknown(cause) => Lookup::Unknown(cause),
        }
    }

    /// Borrows the value or cause and preserves `ProvedAbsent`.
    pub fn as_ref(&self) -> Lookup<&T, &C> {
        match self {
            Lookup::Found(value) => Lookup::Found(value),
            Lookup::ProvedAbsent => Lookup::ProvedAbsent,
            Lookup::Unknown(cause) => Lookup::Unknown(cause),
        }
    }

    /// Converts `Found(x)` to `Certain(Some(x))` and `ProvedAbsent` to
    /// `Certain(None)`. An `Unknown` keeps its cause.
    ///
    /// # Law
    ///
    /// `l.into_verdict().into_lookup() == l`.
    pub fn into_verdict(self) -> Verdict<Option<T>, C> {
        match self {
            Lookup::Found(value) => Verdict::Certain(Some(value)),
            Lookup::ProvedAbsent => Verdict::Certain(None),
            Lookup::Unknown(cause) => Verdict::Unknown(cause),
        }
    }
}
