//! Compare the targets of F# type abbreviations with the names reported by
//! `tools/fcs-dump`. The comparison of whole assemblies checks the names of
//! the abbreviations themselves and omits their targets.
//!
//! For example, in `type IntId = int` the immediate target is
//! `Microsoft.FSharp.Core.int`. Expanding that alias to `System.Int32` would
//! go one step further than the signature does.
//!
//! The Nix development shell provides the .NET 10 SDK for these tests.

use borzoi_assembly::test_support::{fcs_abbreviation_targets, our_abbreviation_targets};
use borzoi_assembly::{Ecma335Assembly, EcmaView};

use crate::common::{ensure_minilib_fs_built, invoke_fcs_dump};

/// Check the exact names FCS reports for an F# alias, a CLR type and an
/// application of a generic type.
#[test]
fn fcs_dump_renders_immediate_logical_targets_for_minilib_fs() {
    let dll_path = ensure_minilib_fs_built();
    let fcs_json = invoke_fcs_dump("entities", dll_path);
    let targets = fcs_abbreviation_targets(&fcs_json);

    // Keyed by (fully-qualified name, generic arity); both fixtures are nullary.
    assert_eq!(
        targets.get(&("MiniLibFs.IntId".to_string(), 0)),
        Some(&Some("Microsoft.FSharp.Core.int".to_string())),
        "`type IntId = int` must render the immediate FSharp.Core logical alias, \
         never the chased `System.Int32`. All abbreviation targets: {targets:#?}",
    );
    assert_eq!(
        targets.get(&("MiniLibFs.S".to_string(), 0)),
        Some(&Some("System.String".to_string())),
        "`type S = System.String` targets a BCL type directly, rendered by its \
         AccessPath+LogicalName FQN. All abbreviation targets: {targets:#?}",
    );
    // A generic app pins the arity is emitted exactly once — the head's logical
    // name already carries the mangled arity, so a naive append would double it
    // (`list``1``1`). The differential can't catch that alone (both sides would
    // double identically), so pin the exact single-arity string here.
    assert_eq!(
        targets.get(&("MiniLibFs.MyIntList".to_string(), 0)),
        Some(&Some(
            "Microsoft.FSharp.Collections.list`1<Microsoft.FSharp.Core.int>".to_string()
        )),
        "`type MyIntList = int list` must render the arity exactly once. \
         All abbreviation targets: {targets:#?}",
    );
}

/// Every target the reader identifies must match FCS exactly. Require at
/// least ten matches so a reader that skips all targets cannot pass.
#[test]
fn rust_decoded_targets_agree_with_fcs_over_minilib_fs() {
    let dll_path = ensure_minilib_fs_built();
    let dll_bytes = std::fs::read(dll_path).expect("read MiniLibFs.dll");
    let view = Ecma335Assembly::parse(&dll_bytes).expect("Ecma335Assembly::parse MiniLibFs");
    let entities = view
        .enumerate_type_defs()
        .expect("enumerate MiniLibFs types");
    let ours = our_abbreviation_targets(&entities);

    let fcs_json = invoke_fcs_dump("entities", dll_path);
    let fcs = fcs_abbreviation_targets(&fcs_json);

    let mut checked = 0usize;
    for (key, decoded) in &ours {
        let Some(rendered) = decoded else {
            continue; // we declined — assert nothing
        };
        let fcs_target = fcs.get(key).unwrap_or_else(|| {
            panic!(
                "the decoder committed a target for {key:?} that fcs-dump has no \
                 abbreviation entry for.\nours: {ours:#?}\nfcs: {fcs:#?}"
            )
        });
        assert_eq!(
            fcs_target.as_ref(),
            Some(rendered),
            "abbreviation-target divergence at {key:?}: ours={rendered:?}, fcs={fcs_target:?}",
        );
        checked += 1;
    }

    // Guard against a vacuous pass: MiniLibFs decodes all ten aliases — the five
    // nullary/typar ones (`IntId`, `S`, `ObjId`, `PointAlias`, `SelfVar`) plus the
    // five structural ones (`MyList`, `MyIntList`, `IntFn`, `NestedFn`, `Pair`).
    assert!(
        checked >= 10,
        "expected to decode all ten aliases; only checked {checked}. ours: {ours:#?}",
    );
}
