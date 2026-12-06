//! Parsing an assembly holds the custom-attribute blobs in memory bounded by
//! the file, however many `CustomAttribute` rows name one blob.
//!
//! ECMA-335 lets any number of rows point at one `#Blob` entry (II.22.10,
//! II.24.2.4), and compilers intern identical blobs, so a reader that copies
//! each row's blob holds row count × blob size: the `shared_attribute_blob`
//! fixture is about one blob long and has 256 rows sharing it. The bound
//! here is a multiple of the file's length.
//!
//! The measurement is of bytes, counted by the test binary's allocator
//! ([`alloc_limit`]), not of time. The case runs in a child copy of the
//! binary ([`stack_probe::run_case_limited`]) so that no other test's
//! allocations reach the count, and the child refuses to hold more than the
//! bound, so a reader that copies per row fails as an allocation past it
//! rather than by taking the memory.

use std::time::Duration;

use borzoi_assembly::Ecma335Assembly;
use borzoi_oracle_harness::alloc_limit;
use borzoi_oracle_harness::stack_probe::{self, Limited};

use crate::common;

/// The child entry's full test path, for [`stack_probe::run_case_limited`].
const CHILD: &str = "attribute_blob_memory::probe_child";

/// The variable that hands the child the fixture's path.
const CASE_VAR: &str = "BORZOI_ASSEMBLY_ATTRIBUTE_BLOB_CASE";

/// How many times the file's length a parse may hold on top of the file.
const FILE_MULTIPLE: usize = 4;

/// How long the child may take; a parse of this fixture takes well under a
/// second when the machine is idle.
const CASE_TIMEOUT: Duration = Duration::from_secs(300);

/// What the emitter's `shared_attribute_blob` shape writes: this many rows
/// whose one shared blob is at least this long.
const SHARED_ROWS: usize = 256;
const SHARED_BLOB_BYTES: usize = 256 * 1024;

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
    let bound = FILE_MULTIPLE * bytes.len();
    assert!(SHARED_ROWS * SHARED_BLOB_BYTES > 16 * bound);

    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("shared_attribute_blob.dll");
    std::fs::write(&path, &bytes).expect("write the fixture");
    let case = path.to_str().expect("a UTF-8 temp path");

    match stack_probe::run_case_limited(CHILD, CASE_VAR, case, CASE_TIMEOUT) {
        Limited::Survived(facts) => {
            let peak: usize = facts
                .strip_prefix("peak=")
                .and_then(|n| n.parse().ok())
                .unwrap_or_else(|| panic!("an unreadable report: {facts:?}"));
            assert!(
                peak <= bound,
                "parsing held {peak} bytes past the file, more than {bound}"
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
    let bound = FILE_MULTIPLE * bytes.len();
    let baseline = alloc_limit::live_bytes();
    alloc_limit::reset_peak();
    alloc_limit::limit_live_bytes(baseline + bound);
    let view = Ecma335Assembly::parse(&bytes).expect("the fixture parses");
    let peak = alloc_limit::peak_bytes() - baseline;
    alloc_limit::limit_live_bytes(usize::MAX);
    drop(view);
    stack_probe::report(&format!("peak={peak}"));
}
