//! Every law the crate documents, checked exhaustively.
//!
//! The domain is finite: values are `0` and `1`, causes `'a'` and `'b'`. So a
//! verdict takes 4 values and a lookup 5, and every function the laws
//! quantify over is enumerated as a table over that domain. A value function
//! is a `[u8; 2]`, a verdict-valued one a `[Verdict; 2]`, and so on. Each law
//! is checked for every combination of its operands. The operations are
//! parametric in the value and cause types, so a law that holds over a
//! two-element domain with every function on it holds over any.

use std::cell::Cell;
use std::collections::BTreeSet;

use borzoi_verdict::{Lookup, Verdict};

type V = Verdict<u8, char>;
type L = Lookup<u8, char>;

const VALUES: [u8; 2] = [0, 1];
const CAUSES: [char; 2] = ['a', 'b'];

fn verdicts() -> Vec<V> {
    let mut all: Vec<V> = VALUES.iter().map(|&x| Verdict::Certain(x)).collect();
    all.extend(CAUSES.iter().map(|&c| Verdict::Unknown(c)));
    all
}

fn lookups() -> Vec<L> {
    let mut all: Vec<L> = VALUES.iter().map(|&x| Lookup::Found(x)).collect();
    all.push(Lookup::ProvedAbsent);
    all.extend(CAUSES.iter().map(|&c| Lookup::Unknown(c)));
    all
}

/// Every verdict on an optional value: what a lookup is the same answer as.
fn optional_verdicts() -> Vec<Verdict<Option<u8>, char>> {
    let mut all: Vec<Verdict<Option<u8>, char>> = vec![Verdict::Certain(None)];
    all.extend(VALUES.iter().map(|&x| Verdict::Certain(Some(x))));
    all.extend(CAUSES.iter().map(|&c| Verdict::Unknown(c)));
    all
}

/// Every function from a two-element domain into `range`, as a table.
fn tables<T: Copy>(range: &[T]) -> Vec<[T; 2]> {
    range
        .iter()
        .flat_map(|&at0| range.iter().map(move |&at1| [at0, at1]))
        .collect()
}

fn at<T: Copy>(table: [T; 2], x: u8) -> T {
    table[usize::from(x)]
}

fn at_cause<T: Copy>(table: [T; 2], c: char) -> T {
    table[CAUSES
        .iter()
        .position(|&k| k == c)
        .expect("a cause of the domain")]
}

#[test]
fn the_domain_is_what_the_laws_assume() {
    // Anti-vacuity: each enumeration is exactly its domain, each element once.
    fn exactly<T: std::fmt::Debug>(items: Vec<T>, expected: &[&str]) {
        let shown: Vec<String> = items.iter().map(|x| format!("{x:?}")).collect();
        let distinct: BTreeSet<&str> = shown.iter().map(String::as_str).collect();
        assert_eq!(shown.len(), expected.len(), "{shown:?}");
        assert_eq!(distinct, expected.iter().copied().collect(), "{shown:?}");
    }
    exactly(
        verdicts(),
        &["Certain(0)", "Certain(1)", "Unknown('a')", "Unknown('b')"],
    );
    exactly(
        lookups(),
        &[
            "Found(0)",
            "Found(1)",
            "ProvedAbsent",
            "Unknown('a')",
            "Unknown('b')",
        ],
    );
    exactly(
        optional_verdicts(),
        &[
            "Certain(None)",
            "Certain(Some(0))",
            "Certain(Some(1))",
            "Unknown('a')",
            "Unknown('b')",
        ],
    );
    // Every function into a range of `n` is one of `n * n` tables, each entry
    // drawn from the range; so `n * n` distinct tables are all of them.
    fn every_function<T: Copy + std::fmt::Debug>(range: &[T]) {
        let all = tables(range);
        let shown: BTreeSet<String> = all.iter().map(|t| format!("{t:?}")).collect();
        let n = range.len();
        assert_eq!((all.len(), shown.len()), (n * n, n * n), "{shown:?}");
    }
    every_function(&VALUES);
    every_function(&CAUSES);
    every_function(&verdicts());
    every_function(&lookups());
    // And each table is read as the function it lists: slot 0 at `0` and
    // `'a'`, slot 1 at `1` and `'b'`.
    for table in tables(&verdicts()) {
        assert_eq!([at(table, 0), at(table, 1)], table);
        assert_eq!([at_cause(table, 'a'), at_cause(table, 'b')], table);
    }
    // Every word up to four letters over each alphabet the sequence sweeps
    // draw from, each once: `n^0 + .. + n^4` distinct words of those letters.
    fn every_word<T: Clone + Eq + std::hash::Hash + std::fmt::Debug>(alphabet: &[T]) {
        let all = words(alphabet, 4);
        let distinct: std::collections::HashSet<&Vec<T>> = all.iter().collect();
        let n = alphabet.len();
        let count = 1 + n + n.pow(2) + n.pow(3) + n.pow(4);
        assert_eq!((all.len(), distinct.len()), (count, count));
        // `n^k` of each length `k`, the empty word once.
        for k in 0..=4u32 {
            let of_length = all.iter().filter(|w| w.len() == k as usize).count();
            assert_eq!(of_length, n.pow(k), "words of length {k}");
        }
        assert!(
            all.iter().flatten().all(|letter| alphabet.contains(letter)),
            "{all:?}"
        );
    }
    every_word(&verdicts());
    every_word(&optional_verdicts());
}

// ---- Verdict --------------------------------------------------------------

#[test]
fn verdict_map_is_a_functor() {
    for v in verdicts() {
        assert_eq!(v.map(|x| x), v);
        for f in tables(&VALUES) {
            for g in tables(&VALUES) {
                assert_eq!(
                    v.map(|x| at(f, x)).map(|x| at(g, x)),
                    v.map(|x| at(g, at(f, x))),
                    "{v:?} {f:?} {g:?}"
                );
            }
        }
    }
}

#[test]
fn verdict_map_cause_is_a_functor() {
    for v in verdicts() {
        assert_eq!(v.map_cause(|c| c), v);
        for f in tables(&CAUSES) {
            for g in tables(&CAUSES) {
                assert_eq!(
                    v.map_cause(|c| at_cause(f, c))
                        .map_cause(|c| at_cause(g, c)),
                    v.map_cause(|c| at_cause(g, at_cause(f, c))),
                    "{v:?} {f:?} {g:?}"
                );
            }
        }
    }
}

#[test]
fn verdict_map_leaves_unknown_and_map_cause_leaves_certain() {
    for v in verdicts() {
        for f in tables(&VALUES) {
            if let Verdict::Unknown(_) = v {
                assert_eq!(v.map(|x| at(f, x)), v);
            }
        }
        for f in tables(&CAUSES) {
            if let Verdict::Certain(_) = v {
                assert_eq!(v.map_cause(|c| at_cause(f, c)), v);
            }
        }
    }
}

#[test]
fn verdict_and_then_is_a_monad() {
    for f in tables(&verdicts()) {
        // Left identity.
        for x in VALUES {
            assert_eq!(Verdict::Certain(x).and_then(|y| at(f, y)), at(f, x));
        }
        // Unknown passes through.
        for c in CAUSES {
            assert_eq!(V::Unknown(c).and_then(|y| at(f, y)), V::Unknown(c));
        }
    }
    for v in verdicts() {
        // Right identity.
        assert_eq!(v.and_then(Verdict::Certain), v);
        // Associativity.
        for f in tables(&verdicts()) {
            for g in tables(&verdicts()) {
                assert_eq!(
                    v.and_then(|x| at(f, x)).and_then(|y| at(g, y)),
                    v.and_then(|x| at(f, x).and_then(|y| at(g, y))),
                    "{v:?} {f:?} {g:?}"
                );
            }
        }
    }
}

#[test]
fn verdict_zip_is_sequencing_and_keeps_the_leftmost_unknown() {
    for v in verdicts() {
        for w in verdicts() {
            assert_eq!(v.zip(w), v.and_then(|x| w.map(|y| (x, y))), "{v:?} {w:?}");
            let expected = match (v, w) {
                (Verdict::Certain(x), Verdict::Certain(y)) => Verdict::Certain((x, y)),
                (Verdict::Unknown(c), _) => Verdict::Unknown(c),
                (Verdict::Certain(_), Verdict::Unknown(c)) => Verdict::Unknown(c),
            };
            assert_eq!(v.zip(w), expected, "{v:?} {w:?}");
        }
    }
}

#[test]
fn verdict_zip_is_associative() {
    for u in verdicts() {
        for v in verdicts() {
            for w in verdicts() {
                assert_eq!(
                    u.zip(v).zip(w).map(|((a, b), c)| (a, (b, c))),
                    u.zip(v.zip(w)),
                    "{u:?} {v:?} {w:?}"
                );
            }
        }
    }
}

/// Every sequence over `alphabet` up to `max_len` long.
fn words<T: Clone>(alphabet: &[T], max_len: usize) -> Vec<Vec<T>> {
    let mut all = vec![vec![]];
    let mut frontier: Vec<Vec<T>> = vec![vec![]];
    for _ in 0..max_len {
        frontier = frontier
            .iter()
            .flat_map(|prefix| {
                alphabet.iter().map(move |letter| {
                    let mut longer = prefix.clone();
                    longer.push(letter.clone());
                    longer
                })
            })
            .collect();
        all.extend(frontier.iter().cloned());
    }
    all
}

/// Every sequence of verdicts up to `max_len` long.
fn sequences(max_len: usize) -> Vec<Vec<V>> {
    words(&verdicts(), max_len)
}

#[test]
fn verdict_collect_into_a_vec_is_a_fold_of_zip() {
    let all = sequences(4);
    assert_eq!(all.len(), 1 + 4 + 16 + 64 + 256);
    for seq in all {
        let folded = seq.iter().fold(
            Verdict::Certain(Vec::new()),
            |acc: Verdict<Vec<u8>, char>, &v| {
                acc.zip(v).map(|(mut xs, x)| {
                    xs.push(x);
                    xs
                })
            },
        );
        let collected: Verdict<Vec<u8>, char> = seq.iter().copied().collect();
        assert_eq!(collected, folded, "{seq:?}");
    }
}

/// How a collection reads the values it is offered: the dimension along
/// which a `FromIterator` target can differ from a `Vec`.
const EVERY: u8 = 0;
/// Reads nothing.
const NOTHING: u8 = 1;
/// Reads one value, then stops.
const FIRST: u8 = 2;
/// Reads up to and including the first `0`, then stops, as an `Option`
/// collection stops at its first `None`.
const THROUGH_ZERO: u8 = 3;
/// Reads to the end, then asks three more times; anything it is given after
/// the end is recorded as `99`, which no model produces.
const ASKS_AFTER_END: u8 = 4;
/// Reads as many values as the lower bound of the size hint it is offered,
/// as a collection that preallocates and fills may.
const LOWER_BOUND: u8 = 5;
/// Reads to the end, recording in [`HINTS`] the size hint it is offered
/// before each read and once after the end.
const RECORDS_HINTS: u8 = 6;
const DISCIPLINES: [u8; 7] = [
    EVERY,
    NOTHING,
    FIRST,
    THROUGH_ZERO,
    ASKS_AFTER_END,
    LOWER_BOUND,
    RECORDS_HINTS,
];

thread_local! {
    /// The size hints the last [`RECORDS_HINTS`] collection was offered. Read
    /// apart from the collection, so that the hints are checked even when the
    /// source's `Unknown` means the collection itself is discarded.
    static HINTS: std::cell::RefCell<Vec<(usize, Option<usize>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// A collection reading by discipline `D`, holding what it read.
#[derive(Debug, PartialEq)]
struct Collector<const D: u8>(Vec<u8>);

impl<const D: u8> FromIterator<u8> for Collector<D> {
    fn from_iter<I: IntoIterator<Item = u8>>(iter: I) -> Self {
        let mut iter = iter.into_iter();
        let mut read = Vec::new();
        match D {
            EVERY => read.extend(&mut iter),
            NOTHING => {}
            FIRST => read.extend(iter.next()),
            THROUGH_ZERO => {
                for x in &mut iter {
                    read.push(x);
                    if x == 0 {
                        break;
                    }
                }
            }
            ASKS_AFTER_END => {
                read.extend(&mut iter);
                for _ in 0..3 {
                    if iter.next().is_some() {
                        read.push(99);
                    }
                }
            }
            LOWER_BOUND => {
                let lower = iter.size_hint().0;
                read.extend(iter.take(lower));
            }
            RECORDS_HINTS => {
                let mut hints = Vec::new();
                loop {
                    hints.push(iter.size_hint());
                    match iter.next() {
                        Some(x) => read.push(x),
                        None => {
                            hints.push(iter.size_hint());
                            break;
                        }
                    }
                }
                HINTS.with(|recorded| *recorded.borrow_mut() = hints);
            }
            _ => unreachable!("a discipline of DISCIPLINES"),
        }
        Collector(read)
    }
}

/// What a collection reading by `discipline` holds after being offered
/// `values` and nothing after them.
fn model(discipline: u8, values: &[u8]) -> Vec<u8> {
    match discipline {
        EVERY | ASKS_AFTER_END | RECORDS_HINTS => values.to_vec(),
        // The collection is offered a lower bound of zero: the source may hold
        // an `Unknown`, after which no value is offered.
        NOTHING | LOWER_BOUND => vec![],
        FIRST => values.iter().copied().take(1).collect(),
        THROUGH_ZERO => match values.iter().position(|&x| x == 0) {
            Some(at) => values[..=at].to_vec(),
            None => values.to_vec(),
        },
        _ => unreachable!("a discipline of DISCIPLINES"),
    }
}

/// The size hint a [`Source`] reports before its end, holding `left` more
/// items: each is honest, and they differ in which bound carries the count.
#[derive(Clone, Copy, Debug)]
enum Hint {
    /// `(left, Some(left))`.
    Exact,
    /// `(0, Some(left + 1))`: neither bound is the count, and the bounds
    /// differ.
    Loose,
    /// `(left, None)`: no upper bound.
    Unbounded,
}
const HINTS_REPORTED: [Hint; 3] = [Hint::Exact, Hint::Loose, Hint::Unbounded];

impl Hint {
    fn upper(self, left: usize) -> Option<usize> {
        match self {
            Hint::Exact => Some(left),
            Hint::Loose => Some(left + 1),
            Hint::Unbounded => None,
        }
    }
}

/// A source yielding `items`, then ending, then yielding `after_end`: an
/// iterator that is not fused. Counts how many items it hands out, and how
/// often it is polled (an end counts as a poll, an item handed out does not
/// count twice).
struct Source {
    items: Vec<V>,
    after_end: Vec<V>,
    hint: Hint,
    next: usize,
    ended: bool,
    handed_out: usize,
    polls: usize,
}

impl Source {
    fn new(items: Vec<V>, after_end: Vec<V>, hint: Hint) -> Self {
        Source {
            items,
            after_end,
            hint,
            next: 0,
            ended: false,
            handed_out: 0,
            polls: 0,
        }
    }
}

impl Iterator for Source {
    type Item = V;

    fn next(&mut self) -> Option<V> {
        let item = if self.next < self.items.len() {
            self.next += 1;
            Some(self.items[self.next - 1])
        } else if !self.ended {
            self.ended = true;
            None
        } else {
            let at = self.next - self.items.len();
            self.next += 1;
            self.after_end.get(at).copied()
        };
        self.handed_out += usize::from(item.is_some());
        self.polls += 1;
        item
    }

    /// As [`Hint`] says before the end. After it, exactly what is left of
    /// `after_end`: a source that resumes says so, with a lower bound that is
    /// not zero, which the collection must still not be offered.
    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.next < self.items.len() || !self.ended {
            let left = self.items.len().saturating_sub(self.next);
            match self.hint {
                Hint::Exact => (left, Some(left)),
                Hint::Loose => (0, Some(left + 1)),
                Hint::Unbounded => (left, None),
            }
        } else {
            let left = self
                .after_end
                .len()
                .saturating_sub(self.next - self.items.len());
            (left, Some(left))
        }
    }
}

/// The documented answer for collecting `seq`, by discipline `D`.
fn expected_collect<const D: u8>(seq: &[V]) -> Verdict<Collector<D>, char> {
    let mut values = Vec::new();
    for v in seq {
        match *v {
            Verdict::Certain(x) => values.push(x),
            Verdict::Unknown(c) => return Verdict::Unknown(c),
        }
    }
    Verdict::Certain(Collector(model(D, &values)))
}

/// The items the source must hand out: up to and including the first
/// `Unknown`, or all of them.
fn expected_reads(seq: &[V]) -> usize {
    seq.iter()
        .position(|v| matches!(v, Verdict::Unknown(_)))
        .map_or(seq.len(), |at| at + 1)
}

/// The times the source must be polled: through the first `Unknown`, or
/// through its first end (one poll more than it has items), and never again.
fn expected_polls(seq: &[V]) -> usize {
    seq.iter()
        .position(|v| matches!(v, Verdict::Unknown(_)))
        .map_or(seq.len() + 1, |at| at + 1)
}

/// Checks collecting by discipline `D` over every sequence and size hint, and
/// returns `D`, so the caller can see which disciplines it ran.
fn check_discipline<const D: u8>() -> u8 {
    // Hidden past the end of the source: never read, never decisive.
    let after_end = vec![Verdict::Unknown('b'), Verdict::Certain(1)];
    for hint in HINTS_REPORTED {
        for seq in sequences(4) {
            check_discipline_on::<D>(&seq, &after_end, hint);
        }
    }
    D
}

fn check_discipline_on<const D: u8>(seq: &[V], after_end: &[V], hint: Hint) {
    let mut source = Source::new(seq.to_vec(), after_end.to_vec(), hint);
    let collected: Verdict<Collector<D>, char> = (&mut source).collect();
    assert_eq!(
        collected,
        expected_collect::<D>(seq),
        "discipline {D}, {hint:?}: {seq:?}"
    );
    assert_eq!(
        source.handed_out,
        expected_reads(seq),
        "discipline {D}, {hint:?}: {seq:?}"
    );
    assert_eq!(
        source.polls,
        expected_polls(seq),
        "polls, discipline {D}, {hint:?}: {seq:?}"
    );
    if D == RECORDS_HINTS {
        // Before each read, a lower bound of zero and the source's upper
        // bound (it holds `n - i` more after `i` reads, and reports it as
        // `hint` says); once the first `Unknown` or the end is reached,
        // nothing more.
        let n = seq.len();
        let certain =
            expected_reads(seq) - usize::from(seq.iter().any(|v| matches!(v, Verdict::Unknown(_))));
        let expected: Vec<(usize, Option<usize>)> = (0..=certain)
            .map(|i| (0, hint.upper(n - i)))
            .chain([(0, Some(0))])
            .collect();
        let recorded = HINTS.with(|recorded| recorded.borrow().clone());
        assert_eq!(recorded, expected, "size hints offered, {hint:?}: {seq:?}");
    }
}

#[test]
fn verdict_collect_gives_the_leftmost_unknown_however_the_collection_reads() {
    // Anti-vacuity: each discipline reads differently on some sequence.
    let probe = [1, 0, 1];
    let models: std::collections::BTreeSet<_> =
        DISCIPLINES.iter().map(|&d| model(d, &probe)).collect();
    assert_eq!(
        models.len(),
        4,
        "EVERY, ASKS_AFTER_END and RECORDS_HINTS model alike, as do NOTHING and LOWER_BOUND"
    );
    let ran = [
        check_discipline::<EVERY>(),
        check_discipline::<NOTHING>(),
        check_discipline::<FIRST>(),
        check_discipline::<THROUGH_ZERO>(),
        check_discipline::<ASKS_AFTER_END>(),
        check_discipline::<LOWER_BOUND>(),
        check_discipline::<RECORDS_HINTS>(),
    ];
    // Each discipline, once.
    assert_eq!(ran, DISCIPLINES);
}

/// Values `items`, then an end, then `after_end`, with the size hint `hint`
/// names before the end; counts how often it is asked for a value.
struct Values {
    items: Vec<u8>,
    after_end: Vec<u8>,
    hint: Hint,
    next: usize,
    asked: usize,
}

impl Iterator for Values {
    type Item = u8;

    fn next(&mut self) -> Option<u8> {
        self.asked += 1;
        let at = self.next;
        self.next += 1;
        match at.cmp(&self.items.len()) {
            std::cmp::Ordering::Less => Some(self.items[at]),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => self.after_end.get(at - self.items.len() - 1).copied(),
        }
    }

    /// As [`Hint`] says, of the items, before the end. After it, exactly what
    /// is left of `after_end`.
    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.next <= self.items.len() {
            let left = self.items.len() - self.next;
            match self.hint {
                Hint::Exact => (left, Some(left)),
                Hint::Loose => (0, Some(left + 1)),
                Hint::Unbounded => (left, None),
            }
        } else {
            let left = self
                .after_end
                .len()
                .saturating_sub(self.next - self.items.len() - 1);
            (left, Some(left))
        }
    }
}

/// What a collection reading by `D` holds after `items`, an end and
/// `after_end` are offered under an exact size hint, and how often it asked
/// for a value.
fn drive<const D: u8>(items: &[u8], after_end: &[u8]) -> (Vec<u8>, usize) {
    drive_hinted::<D>(items, after_end, Hint::Exact)
}

/// As [`drive`], with the size hint as `hint` says.
fn drive_hinted<const D: u8>(items: &[u8], after_end: &[u8], hint: Hint) -> (Vec<u8>, usize) {
    let mut values = Values {
        items: items.to_vec(),
        after_end: after_end.to_vec(),
        hint,
        next: 0,
        asked: 0,
    };
    let Collector(read) = Collector::<D>::from_iter(&mut values);
    (read, values.asked)
}

/// What `Iterator::size_hint` returns.
type SizeHint = (usize, Option<usize>);

/// The size hint `iter` reports before each of `steps` calls to `next`, and
/// what each call yields.
fn trace<I: Iterator>(iter: &mut I, steps: usize) -> Vec<(SizeHint, Option<I::Item>)> {
    (0..steps)
        .map(|_| (iter.size_hint(), iter.next()))
        .collect()
}

#[test]
fn the_fixture_sources_yield_and_hint_as_they_say() {
    // The sources the collect sweeps read: each yields its two items, ends,
    // then yields the two planted after the end, in order. Before each call
    // it reports the size hint its `Hint` names of the items before the end,
    // and after the end exactly what is left of the planted ones: every hint
    // honest throughout.
    let c = |x| Verdict::Certain(x);
    let u = |c| Verdict::Unknown(c);
    let after_end: [SizeHint; 4] = [(2, Some(2)), (1, Some(1)), (0, Some(0)), (0, Some(0))];
    for (hint, before_end) in [
        (Hint::Exact, [(2, Some(2)), (1, Some(1)), (0, Some(0))]),
        (Hint::Loose, [(0, Some(3)), (0, Some(2)), (0, Some(1))]),
        (Hint::Unbounded, [(2, None), (1, None), (0, None)]),
    ] {
        let hints: Vec<SizeHint> = before_end.into_iter().chain(after_end).collect();

        let mut source = Source::new(vec![c(0), u('a')], vec![u('b'), c(1)], hint);
        let traced = trace(&mut source, 7);
        let yielded: Vec<Option<V>> = traced.iter().map(|(_, item)| *item).collect();
        assert_eq!(
            yielded,
            [
                Some(c(0)),
                Some(u('a')),
                None,
                Some(u('b')),
                Some(c(1)),
                None,
                None
            ],
            "{hint:?}"
        );
        let reported: Vec<SizeHint> = traced.iter().map(|(h, _)| *h).collect();
        assert_eq!(reported, hints, "{hint:?}");
        assert_eq!((source.handed_out, source.polls), (4, 7), "{hint:?}");

        let mut values = Values {
            items: vec![1, 0],
            after_end: vec![5, 6],
            hint,
            next: 0,
            asked: 0,
        };
        let traced = trace(&mut values, 7);
        let yielded: Vec<Option<u8>> = traced.iter().map(|(_, item)| *item).collect();
        assert_eq!(
            yielded,
            [Some(1), Some(0), None, Some(5), Some(6), None, None],
            "{hint:?}"
        );
        let reported: Vec<SizeHint> = traced.iter().map(|(h, _)| *h).collect();
        assert_eq!(reported, hints, "{hint:?}");
        assert_eq!(values.asked, 7, "{hint:?}");
    }
}

#[test]
fn each_collection_reads_as_its_discipline_says() {
    // The disciplines the collect law is checked under, held to what each
    // says it does, on `1, 0, 1` offered with an exact size hint.
    let items = [1, 0, 1];
    assert_eq!(drive::<EVERY>(&items, &[]), (vec![1, 0, 1], 4));
    assert_eq!(drive::<NOTHING>(&items, &[]), (vec![], 0));
    assert_eq!(drive::<FIRST>(&items, &[]), (vec![1], 1));
    assert_eq!(drive::<THROUGH_ZERO>(&items, &[]), (vec![1, 0], 2));
    // A zero first stops it at once too.
    assert_eq!(drive::<THROUGH_ZERO>(&[0, 1], &[]), (vec![0], 1));
    // To the end (four asks), then three more.
    assert_eq!(drive::<ASKS_AFTER_END>(&items, &[]), (vec![1, 0, 1], 7));
    // Having read nothing, it still asks three more times.
    assert_eq!(drive::<ASKS_AFTER_END>(&[], &[]), (vec![], 4));
    // What it is given after the end is recorded as 99.
    assert_eq!(
        drive::<ASKS_AFTER_END>(&items, &[5, 5]),
        (vec![1, 0, 1, 99, 99], 7)
    );
    assert_eq!(drive::<LOWER_BOUND>(&items, &[]), (vec![1, 0, 1], 3));
    assert_eq!(drive::<LOWER_BOUND>(&[], &[]), (vec![], 0));
    // The lower bound, whatever the upper: none, or above it.
    assert_eq!(
        drive_hinted::<LOWER_BOUND>(&items, &[], Hint::Unbounded),
        (vec![1, 0, 1], 3)
    );
    assert_eq!(
        drive_hinted::<LOWER_BOUND>(&items, &[], Hint::Loose),
        (vec![], 0)
    );
    assert_eq!(drive::<RECORDS_HINTS>(&items, &[]), (vec![1, 0, 1], 4));
    let recorded = HINTS.with(|recorded| recorded.borrow().clone());
    assert_eq!(
        recorded,
        [3, 2, 1, 0, 0].map(|n| (n, Some(n))),
        "a hint before each read and one after the end"
    );
}

#[test]
fn verdict_collect_into_a_short_circuiting_std_collection() {
    // `Option<Vec<_>>` stops reading at its first `None`; an `Unknown` after
    // it still decides the answer.
    let all = words(&optional_verdicts(), 4);
    assert_eq!(all.len(), 1 + 5 + 25 + 125 + 625);
    for seq in all {
        let first_unknown = seq.iter().find_map(|v| match *v {
            Verdict::Unknown(c) => Some(c),
            Verdict::Certain(_) => None,
        });
        let expected = match first_unknown {
            Some(c) => Verdict::Unknown(c),
            None => Verdict::Certain(
                seq.iter()
                    .map(|v| match *v {
                        Verdict::Certain(o) => o,
                        Verdict::Unknown(_) => unreachable!("no Unknown in this sequence"),
                    })
                    .collect::<Option<Vec<u8>>>(),
            ),
        };
        let collected: Verdict<Option<Vec<u8>>, char> = seq.iter().copied().collect();
        assert_eq!(collected, expected, "{seq:?}");
    }
}

#[test]
fn verdict_as_ref_borrows_the_same_answer() {
    for v in verdicts() {
        assert_eq!(v.as_ref().map(|x| *x).map_cause(|c| *c), v);
    }
}

// ---- Lookup ---------------------------------------------------------------

#[test]
fn lookup_map_is_a_functor() {
    for l in lookups() {
        assert_eq!(l.map(|x| x), l);
        for f in tables(&VALUES) {
            for g in tables(&VALUES) {
                assert_eq!(
                    l.map(|x| at(f, x)).map(|x| at(g, x)),
                    l.map(|x| at(g, at(f, x))),
                    "{l:?} {f:?} {g:?}"
                );
            }
        }
    }
}

#[test]
fn lookup_map_cause_is_a_functor() {
    for l in lookups() {
        assert_eq!(l.map_cause(|c| c), l);
        for f in tables(&CAUSES) {
            for g in tables(&CAUSES) {
                assert_eq!(
                    l.map_cause(|c| at_cause(f, c))
                        .map_cause(|c| at_cause(g, c)),
                    l.map_cause(|c| at_cause(g, at_cause(f, c))),
                    "{l:?} {f:?} {g:?}"
                );
            }
        }
    }
}

#[test]
fn lookup_map_and_map_cause_leave_the_other_variants() {
    for l in lookups() {
        for f in tables(&VALUES) {
            if !matches!(l, Lookup::Found(_)) {
                assert_eq!(l.map(|x| at(f, x)), l);
            }
        }
        for f in tables(&CAUSES) {
            if !matches!(l, Lookup::Unknown(_)) {
                assert_eq!(l.map_cause(|c| at_cause(f, c)), l);
            }
        }
    }
}

#[test]
fn lookup_and_then_is_a_monad() {
    for f in tables(&lookups()) {
        // Left identity.
        for x in VALUES {
            assert_eq!(Lookup::Found(x).and_then(|y| at(f, y)), at(f, x));
        }
        // ProvedAbsent and Unknown pass through.
        assert_eq!(L::ProvedAbsent.and_then(|y| at(f, y)), L::ProvedAbsent);
        for c in CAUSES {
            assert_eq!(L::Unknown(c).and_then(|y| at(f, y)), L::Unknown(c));
        }
    }
    for l in lookups() {
        // Right identity.
        assert_eq!(l.and_then(Lookup::Found), l);
        // Associativity.
        for f in tables(&lookups()) {
            for g in tables(&lookups()) {
                assert_eq!(
                    l.and_then(|x| at(f, x)).and_then(|y| at(g, y)),
                    l.and_then(|x| at(f, x).and_then(|y| at(g, y))),
                    "{l:?} {f:?} {g:?}"
                );
            }
        }
    }
}

#[test]
fn or_shadowed_has_proved_absent_as_identity() {
    for l in lookups() {
        assert_eq!(L::ProvedAbsent.or_shadowed(|| l), l, "{l:?}");
        assert_eq!(l.or_shadowed(|| L::ProvedAbsent), l, "{l:?}");
    }
}

#[test]
fn or_shadowed_never_looks_past_a_found_or_an_unknown_inner_scope() {
    for outer in lookups() {
        for x in VALUES {
            assert_eq!(L::Found(x).or_shadowed(|| outer), L::Found(x), "{outer:?}");
        }
        // The inner scope may hold the name and shadow whatever the outer one
        // finds, so its doubt is the answer.
        for c in CAUSES {
            assert_eq!(
                L::Unknown(c).or_shadowed(|| outer),
                L::Unknown(c),
                "{outer:?}"
            );
        }
    }
}

#[test]
fn or_shadowed_is_associative() {
    for x in lookups() {
        for y in lookups() {
            for z in lookups() {
                assert_eq!(
                    x.or_shadowed(|| y).or_shadowed(|| z),
                    x.or_shadowed(|| y.or_shadowed(|| z)),
                    "{x:?} {y:?} {z:?}"
                );
            }
        }
    }
}

#[test]
fn or_shadowed_asks_the_outer_scope_only_when_the_inner_one_holds_nothing() {
    for inner in lookups() {
        for outer in lookups() {
            let asked = Cell::new(0usize);
            let _ = inner.or_shadowed(|| {
                asked.set(asked.get() + 1);
                outer
            });
            let expected = usize::from(inner == L::ProvedAbsent);
            assert_eq!(asked.get(), expected, "{inner:?} {outer:?}");
        }
    }
}

#[test]
fn lookup_as_ref_borrows_the_same_answer() {
    for l in lookups() {
        assert_eq!(l.as_ref().map(|x| *x).map_cause(|c| *c), l);
    }
}

// ---- The isomorphism -----------------------------------------------------

#[test]
fn lookup_and_optional_verdict_are_the_same_answer() {
    for l in lookups() {
        assert_eq!(l.into_verdict().into_lookup(), l, "{l:?}");
    }
    for v in optional_verdicts() {
        assert_eq!(v.into_lookup().into_verdict(), v, "{v:?}");
    }
    // The correspondence is the documented one, variant by variant.
    assert_eq!(L::ProvedAbsent.into_verdict(), Verdict::Certain(None));
    for x in VALUES {
        assert_eq!(L::Found(x).into_verdict(), Verdict::Certain(Some(x)));
    }
    for c in CAUSES {
        assert_eq!(L::Unknown(c).into_verdict(), Verdict::Unknown(c));
    }
}

#[test]
fn the_isomorphism_commutes_with_map_and_and_then() {
    for l in lookups() {
        for f in tables(&VALUES) {
            assert_eq!(
                l.map(|x| at(f, x)).into_verdict(),
                l.into_verdict().map(|o| o.map(|x| at(f, x))),
                "{l:?} {f:?}"
            );
        }
        for f in tables(&lookups()) {
            assert_eq!(
                l.and_then(|x| at(f, x)).into_verdict(),
                l.into_verdict().and_then(|o| match o {
                    Some(x) => at(f, x).into_verdict(),
                    None => Verdict::Certain(None),
                }),
                "{l:?} {f:?}"
            );
        }
        for f in tables(&CAUSES) {
            assert_eq!(
                l.map_cause(|c| at_cause(f, c)).into_verdict(),
                l.into_verdict().map_cause(|c| at_cause(f, c)),
                "{l:?} {f:?}"
            );
        }
    }
}
