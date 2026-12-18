//! Hand-written edit scripts, which the incremental folds' differentials
//! (`resolve_incremental_diff.rs`, `infer_incremental_diff.rs`) run beside the
//! generated ones (`common::edit_script`), and `fold_field_census.rs` with
//! each field left out of the reuse comparison.
//!
//! A script is data: each snapshot of the project, written out as F# source,
//! one text per Compile item. It is for a [`FoldField`] whose kill would
//! otherwise rest on a seed's chance alignment of several productions, and the
//! census holds it to that field: it must kill the field, under one property
//! or both, and no other field.

use std::path::PathBuf;

use borzoi_sema::test_support::fold_field::FoldField;

/// One hand-written edit script.
pub struct DirectedScript {
    /// The script's name, which the census manifest records its kills under.
    pub name: &'static str,
    /// The one field the script kills.
    pub field: FoldField,
    /// Each Compile item's path, in Compile order, the same at every snapshot.
    pub paths: &'static [&'static str],
    /// The project's sources at each step, one per path; each step after the
    /// first is folded incrementally from the one before.
    pub snapshots: &'static [&'static [&'static str]],
}

impl DirectedScript {
    pub fn paths(&self) -> Vec<PathBuf> {
        self.paths.iter().map(PathBuf::from).collect()
    }

    pub fn snapshots(&self) -> Vec<Vec<String>> {
        self.snapshots
            .iter()
            .map(|snapshot| {
                assert_eq!(
                    snapshot.len(),
                    self.paths.len(),
                    "{}: a snapshot holds one source per path",
                    self.name
                );
                snapshot.iter().map(|src| (*src).to_string()).collect()
            })
            .collect()
    }
}

/// Every directed script.
pub const DIRECTED: &[DirectedScript] = &[
    // Renaming a headerless file's nested module moves only its
    // `OwnModuleSimpleNames`. After the rename an earlier file declares a
    // module `U1`, so the reader's `U1.A1`, past `open M1`, no longer names
    // only the union's owner, and a cold fold declines it; a fold that reused
    // the reader keeps the case it committed to.
    DirectedScript {
        name: "nested_module_renamed_to_an_opened_union",
        field: FoldField::OwnModuleSimpleNames,
        paths: &["/p/M0.fs", "/p/M1.fs", "/p/M2.fs"],
        snapshots: &[
            &[
                "module N0 =\n    let inner = 0\n",
                "module M1\ntype U1 = A1 of int | B1\n",
                "module M2\nopen M1\nlet v = U1.A1\n",
            ],
            &[
                "module U1 =\n    let inner = 0\n",
                "module M1\ntype U1 = A1 of int | B1\n",
                "module M2\nopen M1\nlet v = U1.A1\n",
            ],
        ],
    },
];
