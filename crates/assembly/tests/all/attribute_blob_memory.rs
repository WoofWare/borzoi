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
//! What each fixture's parse retains is held to [`check_retained`]: every
//! kept row reads back as exactly its encoded blob, and the buffer the blobs
//! share is exactly the kept blobs, so an attribute row whose parent never
//! reaches the image keeps nothing of its blob alive, whether no builder takes
//! it (the parameter of a method whose signature did not decode) or a builder
//! takes it and the image then drops what holds it (the generic parameter of a
//! method no type owns).

use std::time::Duration;

use borzoi_assembly::Ecma335Assembly;
use borzoi_assembly::test_support::{
    assembly_attribute_blobs, held_attribute_bytes, parse_charged_bytes, parse_copy_budget,
    type_attribute_blobs,
};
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

/// The `CustomAttribute` value blob (II.23.3) of a constructor taking one
/// string, called with `arg` and no named arguments: the prolog, `arg` as a
/// `SerString` (its length compressed as II.23.2 says), and a zero
/// `NumNamed`. Every fixture here encodes its attributes this way.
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

/// What a parse retained of its attribute blobs, against what it should:
/// `kept` are the blobs of the rows the image holds, as the parse reads them
/// back, and `expected` their encoded blobs, row for row; `buffer` is the
/// buffer every blob is read through. It holds when
///
/// - each kept row reads back as exactly its expected blob, and
/// - the buffer is exactly the concatenation of the distinct expected blobs,
///   each once, so it holds no byte of any other row's blob.
///
/// The second reading is exact for these fixtures, whose kept rows name one
/// blob each and no two blobs overlap or sit out of row order in the heap.
fn check_retained(kept: &[&[u8]], expected: &[&[u8]], buffer: &[u8]) -> Result<(), String> {
    if kept.len() != expected.len() {
        return Err(format!(
            "{} rows kept, {} expected",
            kept.len(),
            expected.len()
        ));
    }
    for (row, (&k, &e)) in kept.iter().zip(expected).enumerate() {
        if k != e {
            return Err(format!(
                "row {row} reads back {} bytes that are not its {}-byte blob",
                k.len(),
                e.len()
            ));
        }
    }
    let mut distinct: Vec<&[u8]> = Vec::new();
    for &e in expected {
        if !distinct.contains(&e) {
            distinct.push(e);
        }
    }
    let concatenated = distinct.concat();
    if buffer != concatenated {
        return Err(format!(
            "the shared buffer holds {} bytes that are not the {} of the kept blobs",
            buffer.len(),
            concatenated.len()
        ));
    }
    Ok(())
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
            // The measured parse is the one whose retention is checked: a
            // reader that dropped or merged rows, or kept part of the blob,
            // would hold less without sharing anything.
            assert_eq!(report.retained, "ok", "what the measured parse retained");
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
    let blob = string_attribute_blob(&[b'x'; SHARED_BLOB_BYTES]);
    let retained = check_retained(
        &type_attribute_blobs(&view, "", "Subject"),
        &[blob.as_slice(); SHARED_ROWS],
        &held_attribute_bytes(&view),
    );
    let report = Report {
        peak,
        retained: retained.err().unwrap_or_else(|| "ok".to_owned()),
    };
    stack_probe::report(&report.spell());
}

/// What the child saw: the most it held past the file while parsing, and
/// what [`check_retained`] made of what that parse retained (`ok`, or why
/// not).
struct Report {
    peak: usize,
    retained: String,
}

impl Report {
    fn spell(&self) -> String {
        format!("peak={} retained={}", self.peak, self.retained)
    }

    fn read(facts: &str) -> Self {
        let (peak, retained) = facts
            .strip_prefix("peak=")
            .and_then(|rest| rest.split_once(" retained="))
            .unwrap_or_else(|| panic!("a malformed report {facts:?}"));
        Self {
            peak: peak
                .parse()
                .unwrap_or_else(|_| panic!("a malformed peak in {facts:?}")),
            retained: retained.to_owned(),
        }
    }
}

/// Whether `needle` occurs in `haystack`.
fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Parse the MetadataEmitter's `shape`, whose image holds one attribute, an
/// `Example.Opaque(kept)` that `read_kept` reads back, and whose heap also
/// holds the blob of an `Example.Opaque(dropped)` on a parent the image does
/// not hold; hold the parse to [`check_retained`].
fn assert_holds_only_kept(
    shape: &str,
    read_kept: fn(&Ecma335Assembly) -> Vec<&[u8]>,
    kept: &[u8],
    dropped: &[u8],
) {
    let bytes = common::emit_metadata_fixture(shape);
    // The dropped blob is in the file's heap, so a buffer of every row's blob
    // would hold it.
    assert!(
        contains(&bytes, &string_attribute_blob(dropped)),
        "{shape}: the fixture has no dropped blob to keep out"
    );
    let view = Ecma335Assembly::parse(&bytes).expect("the fixture parses");
    let kept = string_attribute_blob(kept);
    let retained = check_retained(
        &read_kept(&view),
        &[kept.as_slice()],
        &held_attribute_bytes(&view),
    );
    assert_eq!(retained, Ok(()), "{shape}");
}

/// No builder takes the attribute: its parameter belongs to a method whose
/// signature did not decode, so no parameter is built.
#[test]
fn parse_keeps_no_blob_of_an_attribute_no_builder_takes() {
    assert_holds_only_kept(
        "omitted_param_attribute",
        |view| type_attribute_blobs(view, "", "Host"),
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
        assembly_attribute_blobs,
        b"retained-assembly-attribute",
        b"dropped-generic-parameter-attribute",
    );
}

/// The emitter's `shared_entry:` shapes: for every column of the schema
/// (`tables.rs`) that the parse copies or decodes, and for the embedded
/// resources, 256 rows naming one entry of 16 KiB, so a parse that copies
/// it per row handles 4 MiB from a file of under 32 KiB.
/// `ExportedType.Implementation` is 256 forwarders naming one `AssemblyRef`
/// whose name is the entry, which the parse reads per forwarder, and
/// `MethodImpl.MethodDeclaration` 256 `MethodImpl` rows declaring one getter
/// of a property whose name is the entry, which the parse copies per row;
/// `MethodImpl.AccessorOwners` four `MethodImpl` rows declaring one getter,
/// named by the entry, of 256 properties, each row taking one copy of the
/// declaration per property; and `MethodImpl.EquivalentSignature` 256
/// `MethodImpl` rows declaring a `MemberRef` whose signature differs in its
/// bytes from those of the in-module methods it might name, each row
/// decoding every candidate's signature to compare them.
///
/// The columns left out the parse only compares, or does not read:
/// `Module`, `ModuleRef`, `File`, `ImplMap`, `FieldMarshal`,
/// `DeclSecurity`, `StandAloneSig`, `MethodSpec`, the `Assembly` row (one
/// row), `AssemblyRef.HashValue`, and `CustomAttribute.Value`, whose rows
/// share one buffer (`parse_holds_a_shared_attribute_blob_once`).
const SHARED_ENTRY_COLUMNS: &[&str] = &[
    "TypeDef.Name",
    "TypeDef.Namespace",
    "TypeRef.Name",
    "TypeRef.Namespace",
    "Field.Name",
    "Field.Signature",
    "Constant.Value",
    "MethodDef.Name",
    "MethodDef.Signature",
    "Param.Name",
    "MemberRef.Name",
    "MemberRef.Signature",
    "Property.Name",
    "Property.Type",
    "Event.Name",
    "GenericParam.Name",
    "TypeSpec.Signature",
    "AssemblyRef.Name",
    "AssemblyRef.Culture",
    "AssemblyRef.PublicKeyOrToken",
    "ExportedType.Name",
    "ExportedType.Namespace",
    "ExportedType.Implementation",
    "ManifestResource.Name",
    "ManifestResource.Data",
    "MethodImpl.MethodDeclaration",
    "MethodImpl.AccessorOwners",
    "MethodImpl.EquivalentSignature",
];

/// What each shape's rows share: an entry this long, named by this many rows.
const SHARED_ENTRY_BYTES: usize = 16 * 1024;
const SHARED_ENTRY_ROWS: usize = 256;

/// The child entry and its variable for [`parse_refuses_past_its_copy_budget`].
const BUDGET_CHILD: &str = "attribute_blob_memory::copy_budget_child";
const BUDGET_CASE_VAR: &str = "BORZOI_ASSEMBLY_COPY_BUDGET_CASE";

/// The bytes a parse of a `file_len`-byte shape may hold while it spends its
/// copy budget: what it copies, and what it decodes a signature into, which
/// takes a model node for each byte of the blob (up to about 170 bytes of
/// model per byte of blob, measured on `MethodDef.Signature`, whose every
/// byte is a parameter).
fn budget_allowance(file_len: usize) -> usize {
    256 * parse_copy_budget(file_len)
}

/// Rows sharing one heap entry or resource make the parse refuse the file
/// once it has copied or decoded its budget's worth, holding no more than
/// [`budget_allowance`] meanwhile, whichever column names the entry.
#[test]
fn parse_refuses_past_its_copy_budget() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut wrong = Vec::new();
    for column in SHARED_ENTRY_COLUMNS {
        let bytes = common::emit_metadata_fixture(&format!("shared_entry:{column}"));
        // The rows share the entry only if the file holds it about once.
        assert!(
            bytes.len() > SHARED_ENTRY_BYTES && bytes.len() < 2 * SHARED_ENTRY_BYTES,
            "{column}: the fixture holds one shared entry, so it is about one entry long; \
             it is {} bytes",
            bytes.len()
        );
        assert!(SHARED_ENTRY_ROWS * SHARED_ENTRY_BYTES > 2 * parse_copy_budget(bytes.len()));
        let path = dir.path().join(format!("{column}.dll"));
        std::fs::write(&path, &bytes).expect("write the fixture");
        let case = path.to_str().expect("a UTF-8 temp path");
        match stack_probe::run_case_limited(BUDGET_CHILD, BUDGET_CASE_VAR, case, CASE_TIMEOUT) {
            Limited::Survived(facts) if facts == "refused" => {}
            Limited::Survived(facts) => wrong.push(format!("{column}: {facts}")),
            other => wrong.push(format!(
                "{column}: the parse held more than {} bytes, or ended {other:?}",
                budget_allowance(bytes.len())
            )),
        }
    }
    assert!(
        wrong.is_empty(),
        "parses that were not refused within the copy budget:\n{}",
        wrong.join("\n")
    );
}

#[test]
#[ignore = "child-process entry for parse_refuses_past_its_copy_budget"]
fn copy_budget_child() {
    let Some(path) = stack_probe::requested_case(BUDGET_CASE_VAR) else {
        return;
    };
    let bytes = std::fs::read(&path).expect("read the fixture");
    let baseline = alloc_limit::live_bytes();
    alloc_limit::limit_live_bytes(baseline + budget_allowance(bytes.len()));
    let parsed = Ecma335Assembly::parse(&bytes).map(|_| ());
    alloc_limit::limit_live_bytes(usize::MAX);
    let refusal = "assembly reader: copies out of the heaps and resources exceed the file's budget";
    stack_probe::report(&match parsed {
        Err(e) if e.to_string().contains(refusal) => "refused".to_owned(),
        Err(e) => format!("refused for another reason: {e}"),
        Ok(()) => "parsed".to_owned(),
    });
}

/// The copy budget of a `file_len`-byte image, worked out here rather than
/// read from the product: sixteen times the file, and 256 KiB more.
fn budget_by_hand(file_len: usize) -> usize {
    16 * file_len + 256 * 1024
}

/// A boundary case: a `shared_entry:` shape's columns, the entry's size, and
/// what row `i` of it charges, by the fixture's construction.
struct BoundaryCase {
    columns: &'static str,
    entry: usize,
    per_row: fn(entry: usize, i: usize) -> usize,
}

/// The name `r<i>` the emitter gives row `i` where the entry does not name it.
fn small_name(i: usize) -> usize {
    1 + i.to_string().len()
}

/// One case for each kind of entry the parse charges (a `#Strings` entry, a
/// `#Blob` entry, an embedded resource), and one where a row names the entry
/// by two columns:
///
/// - `TypeRef.Name`: the name, the namespace `r<i>`, and the row's own
///   `mscorlib` reference's name (the emitter adds one per type reference);
/// - `TypeRef.Name+TypeRef.Namespace`: the entry twice, and `mscorlib`;
/// - `AssemblyRef.PublicKeyOrToken`: the key, and the name `r<i>`;
/// - `ManifestResource.Data`: the resource's bytes, and the name `r<i>`.
const BOUNDARY_CASES: [BoundaryCase; 4] = [
    BoundaryCase {
        columns: "TypeRef.Name",
        entry: 16 * 1024,
        per_row: |entry, i| entry + small_name(i) + "mscorlib".len(),
    },
    BoundaryCase {
        columns: "TypeRef.Name+TypeRef.Namespace",
        entry: 16 * 1024,
        per_row: |entry, _| 2 * entry + "mscorlib".len(),
    },
    BoundaryCase {
        columns: "AssemblyRef.PublicKeyOrToken",
        entry: 16 * 1024,
        per_row: |entry, i| entry + small_name(i),
    },
    BoundaryCase {
        columns: "ManifestResource.Data",
        entry: 16 * 1024,
        per_row: |entry, i| entry + small_name(i),
    },
];

/// The case with `rows` rows: the file, and what the test says its parse
/// charges: what the same shape with no rows charges, and each row's share.
fn boundary_fixture(case: &BoundaryCase, rows: usize, base: usize) -> (Vec<u8>, usize) {
    let bytes = common::emit_metadata_fixture(&format!(
        "shared_entry:{}:{rows}:{}",
        case.columns, case.entry
    ));
    let charged = base
        + (0..rows)
            .map(|i| (case.per_row)(case.entry, i))
            .sum::<usize>();
    (bytes, charged)
}

/// At the budget's edge, for each kind of entry and for a row naming the entry
/// twice: the most rows whose charges, as the test counts them, fit the budget
/// worked out by hand parse, and charge exactly that; one row more is refused.
/// The edge is found by emitting the shape at row counts around the estimate,
/// since a row also grows the file, and so the budget.
#[test]
fn parse_is_refused_exactly_past_its_copy_budget() {
    let refusal = "assembly reader: copies out of the heaps and resources exceed the file's budget";
    for case in &BOUNDARY_CASES {
        let empty = common::emit_metadata_fixture(&format!(
            "shared_entry:{}:0:{}",
            case.columns, case.entry
        ));
        let base = parse_charged_bytes(&Ecma335Assembly::parse(&empty).expect("no rows parse"));
        let fits = |rows: usize| {
            let (bytes, charged) = boundary_fixture(case, rows, base);
            let fits = charged <= budget_by_hand(bytes.len());
            (fits, bytes, charged)
        };
        // An estimate from the empty file's budget, then the edge by steps.
        let mut rows = (budget_by_hand(empty.len()) - base) / (case.per_row)(case.entry, 0);
        while !fits(rows).0 {
            rows -= 1;
        }
        while fits(rows + 1).0 {
            rows += 1;
        }
        let (under, charged, _) = {
            let (_, bytes, charged) = fits(rows);
            (bytes, charged, ())
        };
        let budget = budget_by_hand(under.len());
        assert!(
            budget - charged < (case.per_row)(case.entry, rows),
            "{}: {rows} rows are not at the edge: {charged} of {budget}",
            case.columns
        );
        let view = Ecma335Assembly::parse(&under).unwrap_or_else(|e| {
            panic!("{}: {rows} rows, {charged} of {budget}: {e}", case.columns)
        });
        assert_eq!(
            parse_charged_bytes(&view),
            charged,
            "{}: {rows} rows charge what the test counts",
            case.columns
        );
        let (_, over, over_charged) = fits(rows + 1);
        match Ecma335Assembly::parse(&over) {
            Err(e) if e.to_string().contains(refusal) => {}
            other => panic!(
                "{}: {} rows charge {over_charged} of {}, and the parse gives {:?}",
                case.columns,
                rows + 1,
                budget_by_hand(over.len()),
                other.map(|v| parse_charged_bytes(&v))
            ),
        }
        eprintln!(
            "[copy-boundary] {}: {rows} rows charge {charged} of {budget}; one more is refused",
            case.columns
        );
    }
}

/// A fixture charging exactly `over` bytes past its file's budget: the case,
/// its row count and its entry size.
struct ExactCase {
    case: usize,
    rows: usize,
    entry: usize,
    over: usize,
}

/// Fixtures that charge their whole budget and no more (`over` 0), and one
/// byte more (`over` 1), found by a search over row counts and entry sizes.
/// The file grows in whole alignment units, so within one unit an entry a byte
/// longer adds a byte per row to the charge and leaves the budget where it is:
/// a row count has an entry size landing exactly on its target only when the
/// room left at that unit is a multiple of the row count. For the row naming
/// the entry twice the room must be a multiple of twice the row count, and a
/// search over row counts to 1,500 found none, so that case is held only to
/// the edge by [`parse_is_refused_exactly_past_its_copy_budget`].
const EXACT_CASES: [ExactCase; 6] = [
    ExactCase {
        case: 0,
        rows: 102,
        entry: 3924,
        over: 0,
    },
    ExactCase {
        case: 0,
        rows: 35,
        entry: 16372,
        over: 1,
    },
    ExactCase {
        case: 2,
        rows: 76,
        entry: 5386,
        over: 0,
    },
    ExactCase {
        case: 2,
        rows: 133,
        entry: 2953,
        over: 1,
    },
    ExactCase {
        case: 3,
        rows: 30,
        entry: 21295,
        over: 0,
    },
    ExactCase {
        case: 3,
        rows: 65,
        entry: 6298,
        over: 1,
    },
];

/// At exactly the budget, for each kind of entry: a parse whose charges, as
/// the test counts them, come to the budget worked out by hand is accepted and
/// charges exactly that, and one charging a byte more is refused.
#[test]
fn parse_is_accepted_at_exactly_its_copy_budget() {
    let refusal = "assembly reader: copies out of the heaps and resources exceed the file's budget";
    for exact in &EXACT_CASES {
        let case = &BOUNDARY_CASES[exact.case];
        let empty = common::emit_metadata_fixture(&format!(
            "shared_entry:{}:0:{}",
            case.columns, exact.entry
        ));
        let base = parse_charged_bytes(&Ecma335Assembly::parse(&empty).expect("no rows parse"));
        let (bytes, charged) = boundary_fixture(
            &BoundaryCase {
                entry: exact.entry,
                ..*case
            },
            exact.rows,
            base,
        );
        let budget = budget_by_hand(bytes.len());
        let what = format!(
            "{}: {} rows of {} bytes",
            case.columns, exact.rows, exact.entry
        );
        assert_eq!(
            charged,
            budget + exact.over,
            "{what} are meant to charge {} past the budget",
            exact.over
        );
        match (exact.over, Ecma335Assembly::parse(&bytes)) {
            (0, Ok(view)) => assert_eq!(
                parse_charged_bytes(&view),
                budget,
                "{what} charge the whole budget"
            ),
            (0, Err(e)) => panic!("{what} charge the whole budget, {budget}, and are refused: {e}"),
            (_, Err(e)) if e.to_string().contains(refusal) => {}
            (_, other) => panic!(
                "{what} charge {charged} of {budget}, and the parse gives {:?}",
                other.map(|v| parse_charged_bytes(&v))
            ),
        }
    }
}
