//! [`AttributeBlob::share`] against a naive reading of the heap.

use std::ops::Range;
use std::sync::Arc;

use proptest::prelude::*;

use super::model::AttributeBlob;

/// A heap, and ranges within it: few enough positions that ranges overlap,
/// nest, touch, repeat and are empty often.
fn heap_and_ranges() -> impl Strategy<Value = (Vec<u8>, Vec<Range<usize>>)> {
    prop::collection::vec(any::<u8>(), 0..48).prop_flat_map(|heap| {
        let len = heap.len();
        let range = (0..=len, 0..=len).prop_map(|(a, b)| a.min(b)..a.max(b));
        (Just(heap), prop::collection::vec(range, 0..12))
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    /// Each blob is its range's bytes of the heap; every blob is a range of
    /// one buffer; and that buffer holds each heap position some range covers
    /// exactly once, and nothing else, with no spare capacity.
    #[test]
    fn share_holds_the_union_of_the_ranges_once((heap, ranges) in heap_and_ranges()) {
        let blobs = AttributeBlob::share(&heap, &ranges);
        prop_assert_eq!(blobs.len(), ranges.len());
        for (blob, range) in blobs.iter().zip(&ranges) {
            prop_assert_eq!(blob.bytes(), &heap[range.clone()]);
        }
        if let Some(first) = blobs.first() {
            for blob in &blobs {
                prop_assert!(Arc::ptr_eq(first.buffer(), blob.buffer()));
            }
            let mut covered = vec![false; heap.len()];
            for range in &ranges {
                covered[range.clone()].fill(true);
            }
            let union = covered.iter().filter(|&&c| c).count();
            prop_assert_eq!(first.buffer().len(), union);
            // `Vec::with_capacity` allocates exactly what it is asked for, so
            // the buffer holds no slack from growing as it was filled.
            prop_assert_eq!(first.buffer().capacity(), union);
        }
    }
}
