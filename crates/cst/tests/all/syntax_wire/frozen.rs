//! Bytes written when each facade's schema was last changed keep reading.
//!
//! `frozen/<facade>.wire` holds files drawn from the schema, each after its length
//! in four bytes, the lowest first, which between them fill every place in it. A
//! generator is built against a schema and given bytes by a host built later, so a
//! change under which these are refused, or read otherwise, is one that every
//! generator already built would meet. It may be meant (the facade's lock gained
//! an accessor, or the format changed): then the schema has another digest, and
//! those of its facade are written again, with
//!
//! ```sh
//! BORZOI_FREEZE_WIRES=1 nix develop -c cargo test -p borzoi-cst --test all syntax_wire::frozen::
//! ```
//!
//! which leaves the wires of every other schema as they are.
//! `tools/ci/facade-lock-check.sh` lets no wire change that is of the same schema.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use proptest::strategy::{Strategy, ValueTree};
use proptest::test_runner::TestRunner;

use super::CASES;
use super::drawn::{all_places, check_bytes, places, tape};
use super::schema::{Draw, File, Schema};

fn path(module: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/all/syntax_wire/frozen")
        .join(format!("{module}.wire"))
}

/// Files that between them fill every place of `schema`: of those drawn, each
/// that fills one no file before it did.
fn draw(schema: &Schema) -> Vec<Vec<u8>> {
    let wanted = all_places(schema).len();
    let mut runner = TestRunner::deterministic();
    let mut seen = BTreeSet::new();
    let mut kept = Vec::new();
    while seen.len() < wanted {
        let tape = tape(400).new_tree(&mut runner).expect("a tape").current();
        let file = Draw::file(schema, &tape);
        let before = seen.len();
        places(schema, &file, &mut seen);
        if seen.len() > before {
            kept.push(file.encoded(schema));
        }
    }
    kept
}

/// The wires in a frozen file's bytes.
fn split(mut bytes: &[u8]) -> Vec<&[u8]> {
    let mut wires = Vec::new();
    while let Some((len, rest)) = bytes.split_first_chunk() {
        let (wire, rest) = rest.split_at(u32::from_le_bytes(*len) as usize);
        wires.push(wire);
        bytes = rest;
    }
    assert!(bytes.is_empty(), "a length cut short");
    wires
}

#[test]
fn frozen_bytes_keep_reading() {
    for (case, schema) in CASES.iter() {
        let path = path(case.module);
        let is_of_schema = std::fs::read(&path).is_ok_and(|bytes| {
            let digest = bytes.get(4..12);
            digest == Some(&schema.digest.to_le_bytes())
        });
        if !is_of_schema && std::env::var_os("BORZOI_FREEZE_WIRES").is_some() {
            let mut bytes = Vec::new();
            for wire in draw(schema) {
                bytes.extend((wire.len() as u32).to_le_bytes());
                bytes.extend(wire);
            }
            std::fs::write(&path, bytes).expect("write the wires");
        }
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut seen = BTreeSet::new();
        for (i, wire) in split(&bytes).into_iter().enumerate() {
            assert_eq!(
                check_bytes(case, schema, wire),
                Ok(None),
                "{} {i}: a wire written before is refused, as every generator built before would \
                 refuse one written now; `frozen.rs` says what to do if that is meant",
                case.module
            );
            let file = File::decode(schema, wire).expect("a file of the schema");
            places(schema, &file, &mut seen);
        }
        assert_eq!(seen, all_places(schema), "{}", case.module);
    }
}
