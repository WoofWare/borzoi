//! [`BlobUnion`] against a naive reading of the heap, and its refusal of a
//! range that does not lie within the heap.

use std::ops::Range;

use borzoi_oracle_harness::panic_silence::catch_unwind_silent;
use proptest::prelude::*;

use super::model::BlobUnion;

/// A range within a heap of `len` bytes.
fn range_within(len: usize) -> impl Strategy<Value = Range<usize>> {
    (0..=len, 0..=len).prop_map(|(a, b)| a.min(b)..a.max(b))
}

/// A heap, ranges within it, and a range to look up: few enough positions
/// that ranges overlap, nest, touch, repeat and are empty often, and that the
/// lookup is often held and often not. The lookup may also end one byte past
/// the heap, where no range can reach.
fn heap_ranges_and_query() -> impl Strategy<Value = (Vec<u8>, Vec<Range<usize>>, Range<usize>)> {
    prop::collection::vec(any::<u8>(), 0..48).prop_flat_map(|heap| {
        let len = heap.len();
        (
            Just(heap),
            prop::collection::vec(range_within(len), 0..12),
            range_within(len + 1),
        )
    })
}

/// A range whose ends are each anywhere from the heap's start to two bytes past
/// its end, in either order: reversed, empty, within the heap, and running
/// past it.
fn range_near(len: usize) -> impl Strategy<Value = Range<usize>> {
    (0..=len + 2, 0..=len + 2).prop_map(|(start, end)| start..end)
}

/// A heap and ranges of it, mostly within it and some not, so that a bad
/// range sits among good ones that it can sort before, after, inside or
/// against, as well as alone.
fn heap_and_ranges_near() -> impl Strategy<Value = (Vec<u8>, Vec<Range<usize>>)> {
    prop::collection::vec(any::<u8>(), 0..16).prop_flat_map(|heap| {
        let len = heap.len();
        let range = prop_oneof![3 => range_within(len), 1 => range_near(len)];
        (Just(heap), prop::collection::vec(range, 0..6))
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    /// `fill` refuses exactly the sets of ranges with one that does not lie
    /// within the heap (reversed, or ending past the heap's end), wherever it
    /// sorts among the others, and takes every other set.
    #[test]
    fn fill_refuses_exactly_a_range_outside_the_heap((heap, ranges) in heap_and_ranges_near()) {
        let outside = ranges.iter().any(|r| r.start > r.end || r.end > heap.len());
        let filled = catch_unwind_silent(|| {
            BlobUnion::fill(&heap, ranges.clone());
        });
        prop_assert_eq!(
            filled.is_err(),
            outside,
            "{:?} over a heap of {} bytes",
            ranges,
            heap.len()
        );
    }

    /// The union hands back each range's bytes of the heap; its buffer holds
    /// each heap position some range covers exactly once, and nothing else,
    /// with no spare capacity; and a non-empty range it was not given is held
    /// exactly when every position of it is covered, and refused otherwise,
    /// a range running past the heap included.
    #[test]
    fn union_holds_the_ranges_once((heap, ranges, query) in heap_ranges_and_query()) {
        let union = BlobUnion::fill(&heap, ranges.clone());
        for range in &ranges {
            prop_assert_eq!(union.get(range), &heap[range.clone()]);
        }
        let mut covered = vec![false; heap.len()];
        for range in &ranges {
            covered[range.clone()].fill(true);
        }
        let size = covered.iter().filter(|&&c| c).count();
        prop_assert_eq!(union.buffer().len(), size);
        // `Vec::with_capacity` allocates exactly what it is asked for, so the
        // buffer holds no slack from growing as it was filled.
        prop_assert_eq!(union.buffer().capacity(), size);
        if !query.is_empty() {
            // A position past the heap is one no range covers.
            let held = covered
                .get(query.clone())
                .is_some_and(|positions| positions.iter().all(|&c| c));
            match catch_unwind_silent(|| union.get(&query).to_vec()) {
                Ok(bytes) => {
                    prop_assert!(held, "{:?} is not covered, yet was read", query);
                    prop_assert_eq!(bytes, &heap[query.clone()]);
                }
                Err(_) => prop_assert!(!held, "{:?} is covered, yet was refused", query),
            }
        }
    }
}
