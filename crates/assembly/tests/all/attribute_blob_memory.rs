//! Parsing an assembly holds the custom-attribute blobs in memory bounded by
//! the file, however many `CustomAttribute` rows name one blob.
//!
//! ECMA-335 lets any number of rows point at one `#Blob` entry (II.22.10,
//! II.24.2.4), and compilers intern identical blobs, so a reader that copies
//! each row's blob holds row count × blob size: the `shared_attribute_blob`
//! fixture is about one blob long and has 256 rows sharing it. The bound
//! here is one and a half times the file's length.
//!
//! The measurement is of bytes, counted by the test binary's allocator
//! ([`alloc_limit`]), not of time. The case runs in a child copy of the
//! binary ([`stack_probe::run_case_limited`]) so that no other test's
//! allocations reach the count, and the child refuses to hold more than the
//! bound, so a reader that copies per row fails as an allocation past it
//! rather than by taking the memory.
//!
//! The buffer the blobs share holds the blobs of the attributes the image
//! holds and no others: an attribute row whose parent never reaches the image
//! keeps nothing of its blob alive, whether no builder takes it (the parameter
//! of a method whose signature did not decode) or a builder takes it and the
//! image then drops what holds it (the generic parameter of a method no type
//! owns).

use std::time::Duration;

use borzoi_assembly::Ecma335Assembly;
use borzoi_assembly::test_support::{held_attribute_bytes, type_attribute_blobs};
use borzoi_oracle_harness::alloc_limit;
use borzoi_oracle_harness::stack_probe::{self, Limited};

use crate::common;

/// The child entry's full test path, for [`stack_probe::run_case_limited`].
const CHILD: &str = "attribute_blob_memory::probe_child";

/// The variable that hands the child the fixture's path.
const CASE_VAR: &str = "BORZOI_ASSEMBLY_ATTRIBUTE_BLOB_CASE";

/// The bytes a parse of a `file_len`-byte fixture may hold past the file:
/// one file's worth for the shared blob, which is most of the file, and half
/// as much again for the rest of the model. A second copy of the blob, even
/// one held only while the first is copied into it, is past it.
fn allowance(file_len: usize) -> usize {
    file_len + file_len / 2
}

/// How long the child may take; a parse of this fixture takes well under a
/// second when the machine is idle.
const CASE_TIMEOUT: Duration = Duration::from_secs(300);

/// What the emitter's `shared_attribute_blob` shape writes: this many rows
/// sharing the blob of an `Example.Opaque` whose string is this many `x`s.
const SHARED_ROWS: usize = 256;
const SHARED_BLOB_BYTES: usize = 256 * 1024;

/// The encoded blob every row of the `shared_attribute_blob` shape names.
fn shared_blob() -> Vec<u8> {
    string_attribute_blob(&[b'x'; SHARED_BLOB_BYTES])
}

#[test]
fn parse_holds_a_shared_attribute_blob_once() {
    let bytes = common::emit_metadata_fixture("shared_attribute_blob");
    // The fixture is the shape under test only if the rows share the blob:
    // the file is shorter than two copies of it, and a copy per row would be
    // far past the bound.
    assert!(
        bytes.len() > SHARED_BLOB_BYTES && bytes.len() < 2 * SHARED_BLOB_BYTES,
        "the fixture holds one shared blob, so it is about one blob long; it is {} bytes",
        bytes.len()
    );
    let bound = allowance(bytes.len());
    assert!(SHARED_ROWS * SHARED_BLOB_BYTES > 16 * bound);
    // And a second copy of the blob, even a passing one, is past it.
    assert!(
        bound < 2 * SHARED_BLOB_BYTES,
        "an allowance of {bound} bytes admits two copies of the blob"
    );

    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("shared_attribute_blob.dll");
    std::fs::write(&path, &bytes).expect("write the fixture");
    let case = path.to_str().expect("a UTF-8 temp path");

    match stack_probe::run_case_limited(CHILD, CASE_VAR, case, CASE_TIMEOUT) {
        Limited::Survived(facts) => {
            let report = Report::read(&facts);
            assert!(
                report.peak <= bound,
                "parsing held {} bytes past the file, more than {bound}",
                report.peak
            );
            // The measured parse kept every row, each reading back as exactly
            // the shared blob: a reader that dropped or merged rows, or kept
            // part of the blob, would hold less without sharing anything.
            assert_eq!(
                report.rows, SHARED_ROWS,
                "the attribute rows the parse kept"
            );
            assert_eq!(
                report.exact, SHARED_ROWS,
                "the kept attributes whose blob is exactly the shared one"
            );
        }
        Limited::OutOfMemory => panic!(
            "parsing a {}-byte assembly whose {SHARED_ROWS} attribute rows share one blob \
             held more than {bound} bytes past the file",
            bytes.len()
        ),
        other => panic!("the parse probe ended {other:?}"),
    }
}

#[test]
#[ignore = "child-process entry for parse_holds_a_shared_attribute_blob_once"]
fn probe_child() {
    let Some(path) = stack_probe::requested_case(CASE_VAR) else {
        return;
    };
    let bytes = std::fs::read(&path).expect("read the fixture");
    let bound = allowance(bytes.len());
    let baseline = alloc_limit::live_bytes();
    alloc_limit::reset_peak();
    alloc_limit::limit_live_bytes(baseline + bound);
    let view = Ecma335Assembly::parse(&bytes).expect("the fixture parses");
    let peak = alloc_limit::peak_bytes() - baseline;
    alloc_limit::limit_live_bytes(usize::MAX);
    let kept = type_attribute_blobs(&view, "", "Subject");
    let expected = shared_blob();
    let report = Report {
        peak,
        rows: kept.len(),
        exact: kept.iter().filter(|&&b| b == expected.as_slice()).count(),
    };
    stack_probe::report(&report.spell());
}

/// What the child saw: the most it held past the file while parsing, the
/// attribute rows that parse kept on `Subject`, and how many of them read back
/// as exactly the shared blob.
struct Report {
    peak: usize,
    rows: usize,
    exact: usize,
}

impl Report {
    fn spell(&self) -> String {
        format!("peak={} rows={} exact={}", self.peak, self.rows, self.exact)
    }

    fn read(facts: &str) -> Self {
        let field = |key: &str| -> usize {
            facts
                .split(' ')
                .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
                .unwrap_or_else(|| panic!("no {key} in the report {facts:?}"))
        };
        Self {
            peak: field("peak"),
            rows: field("rows"),
            exact: field("exact"),
        }
    }
}

/// Whether `needle` occurs in `haystack`.
fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// The `CustomAttribute` value blob (II.23.3) of a constructor taking one
/// string, called with `arg` and no named arguments: the prolog, `arg` as a
/// `SerString` (its length compressed as II.23.2 says), and a zero
/// `NumNamed`.
fn string_attribute_blob(arg: &[u8]) -> Vec<u8> {
    let len = u32::try_from(arg.len()).expect("a length under 2^29");
    let mut blob = vec![0x01, 0x00];
    match len {
        0..0x80 => blob.push(len as u8),
        0x80..0x4000 => blob.extend_from_slice(&(0x8000 | len as u16).to_be_bytes()),
        0x4000..0x2000_0000 => blob.extend_from_slice(&(0xC000_0000 | len).to_be_bytes()),
        _ => panic!("no compressed length for {len}"),
    }
    blob.extend_from_slice(arg);
    blob.extend_from_slice(&[0x00, 0x00]);
    blob
}

/// Parse the MetadataEmitter's `shape`, whose image holds one attribute, an
/// `Example.Opaque(kept)`, and whose heap also holds the blob of an
/// `Example.Opaque(dropped)` on a parent the image does not hold. The buffer
/// the attribute blobs share is the kept blob, byte for byte.
fn assert_holds_only_kept(shape: &str, kept: &[u8], dropped: &[u8]) {
    let bytes = common::emit_metadata_fixture(shape);
    let (kept, dropped) = (string_attribute_blob(kept), string_attribute_blob(dropped));
    // Both blobs are in the file's heap, so a buffer of every row's blob would
    // hold the dropped one.
    assert!(
        contains(&bytes, &kept) && contains(&bytes, &dropped),
        "{shape}"
    );
    let view = Ecma335Assembly::parse(&bytes).expect("the fixture parses");
    assert_eq!(
        held_attribute_bytes(&view),
        kept,
        "{shape}: the buffer holds the kept attribute's blob and nothing else"
    );
}

/// No builder takes the attribute: its parameter belongs to a method whose
/// signature did not decode, so no parameter is built.
#[test]
fn parse_keeps_no_blob_of_an_attribute_no_builder_takes() {
    assert_holds_only_kept(
        "omitted_param_attribute",
        b"retained-type-attribute",
        b"omitted-parameter-attribute",
    );
}

/// A builder takes the attribute, and the image then drops what holds it: the
/// generic parameter of a method no type owns.
#[test]
fn parse_keeps_no_blob_of_an_attribute_taken_then_dropped() {
    assert_holds_only_kept(
        "ownerless_generic_param_attribute",
        b"retained-assembly-attribute",
        b"dropped-generic-parameter-attribute",
    );
}
