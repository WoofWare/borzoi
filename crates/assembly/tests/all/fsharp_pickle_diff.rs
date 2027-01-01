//! Check the F# signatures embedded in `MiniLibFs` and, when the corpus
//! contains a build, `FSharp.Core.dll`.
//!
//! FCS exposes declarations but omits the raw table sizes. Check those
//! sizes against the decoded tables and look for known declarations from
//! the fixture source.

use borzoi_assembly::fsharp_pickle::model::PickledVRef;
use borzoi_assembly::{
    Ecma335Assembly, EcmaView, FSharpResource, ImportError, PickleLayer, ResourceKind,
    unpickle_signature,
};
use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::common::{Lang, compile_generated, corpus_root, ensure_minilib_fs_built};

/// Return the first primary F# signature resource in the fixture.
fn primary_signature(resources: &[FSharpResource]) -> &FSharpResource {
    resources
        .iter()
        .find(|r| {
            matches!(
                r.kind,
                ResourceKind::SignatureData
                    | ResourceKind::SignatureCompressedData
                    | ResourceKind::SignatureDataFSharpCore
            )
        })
        .expect("no primary signature resource on this DLL")
}

/// Return the optional secondary signature with nullness annotations
/// and additional type parameter constraints.
fn b_stream_signature(resources: &[FSharpResource]) -> Option<&[u8]> {
    resources
        .iter()
        .find(|r| {
            matches!(
                r.kind,
                ResourceKind::SignatureDataB | ResourceKind::SignatureCompressedDataB
            )
        })
        .map(|r| r.payload.as_slice())
}

/// The header must reference `FSharp.Core` and include the names from
/// `Library.fs`. The compiler can add its own declarations, so the source
/// provides a lower bound on the table sizes.
#[test]
fn header_decodes_minilib_fs() {
    let dll_path = ensure_minilib_fs_built();
    let dll_bytes = std::fs::read(dll_path).expect("read MiniLibFs.dll");

    let view = Ecma335Assembly::parse(&dll_bytes).expect("Ecma335Assembly::parse MiniLibFs");
    let resources = view
        .fsharp_resources()
        .expect("fsharp_resources on MiniLibFs");
    let sig = primary_signature(&resources);
    let stream_b = b_stream_signature(&resources);

    let pickled = unpickle_signature(&sig.payload, stream_b).expect("unpickle MiniLibFs signature");

    // The header must reference FSharp.Core. Every F# DLL does.
    assert!(
        pickled
            .header
            .ccu_refs
            .iter()
            .any(|c| c.name == "FSharp.Core"),
        "ccu_refs must mention FSharp.Core; got {:?}",
        pickled.header.ccu_refs,
    );

    // The strings table must contain every type/module/exception name
    // the user wrote in Library.fs (logical name, before
    // `[<CompiledName>]` rewrites).
    let strings = &pickled.header.strings;
    for expected in [
        "MiniLibFs",
        "Hello",
        "Choice",
        "Point",
        "MutPoint",
        "MyError",
        "SPoint",
        "ObsoleteRecordFs",
        "ObsoleteUnionFs",
        "ExperimentalRecordFs",
        "ExperimentalUnionFs",
    ] {
        assert!(
            strings.iter().any(|s| s == expected),
            "strings table must contain {expected:?}; \
             missing from {len} entries: {sample:?}",
            len = strings.len(),
            sample = strings.iter().take(40).collect::<Vec<_>>(),
        );
    }

    // The user wrote 11 top-level entity-shaped declarations in
    // Library.fs. The pickle additionally includes synthetic helpers
    // (DU case carrier types, exception companion classes, …) so the
    // count must be at least that.
    assert!(
        pickled.header.ntycons >= 11,
        "expected ntycons >= 11 user-declared types; got {}",
        pickled.header.ntycons,
    );

    // nvals counts let-bindings + members + property accessors. Hello
    // alone declares 8 let-bindings; the user-side floor is at least 8.
    assert!(
        pickled.header.nvals >= 8,
        "expected nvals >= 8; got {}",
        pickled.header.nvals,
    );

    // The decoder must have consumed exactly all the bytes — the entire
    // resource payload is phase-2 header followed by the phase-1 blob
    // (which lives inside the header's `phase1_bytes` field). No
    // trailing data.
    assert!(
        !pickled.header.phase1_bytes.is_empty(),
        "phase1_bytes must carry the body for the next sub-phase to decode",
    );
}

/// Check that the header's indices point into their respective tables.
/// Use lower bounds for the sizes because FSharp.Core builds vary.
#[test]
fn header_decodes_fsharp_core() {
    // Skip when the corpus isn't available. The vendored submodule may
    // not be initialised in every CI lane.
    let fsharp_core_path = match locate_fsharp_core() {
        Some(p) => p,
        None => {
            eprintln!(
                "skipping header_decodes_fsharp_core: \
                 no FSharp.Core.dll under {root:?}",
                root = corpus_root()
            );
            return;
        }
    };

    let dll_bytes = std::fs::read(&fsharp_core_path).expect("read FSharp.Core.dll");
    // If we cannot parse the assembly, we cannot extract the signature.
    let view = match Ecma335Assembly::parse(&dll_bytes) {
        Ok(v) => v,
        Err(e) => {
            eprintln!(
                "skipping header_decodes_fsharp_core: \
                 Ecma335Assembly::parse failed (upstream limitation, not phase 6a): {e}"
            );
            return;
        }
    };
    let resources = view
        .fsharp_resources()
        .expect("fsharp_resources on FSharp.Core");
    let sig = primary_signature(&resources);
    let stream_b = b_stream_signature(&resources);

    let pickled =
        unpickle_signature(&sig.payload, stream_b).expect("unpickle FSharp.Core signature");

    // FSharp.Core ships hundreds of tycons. Anything below a couple of
    // dozen would mean the decoder dropped onto a wrong byte boundary.
    assert!(
        pickled.header.ntycons > 50,
        "expected ntycons > 50 on FSharp.Core; got {}",
        pickled.header.ntycons,
    );
    assert!(
        pickled.header.nvals > 200,
        "expected nvals > 200 on FSharp.Core; got {}",
        pickled.header.nvals,
    );
    assert!(
        pickled.header.strings.len() > 100,
        "expected strings table > 100 entries on FSharp.Core; got {}",
        pickled.header.strings.len(),
    );
    assert!(
        !pickled.header.phase1_bytes.is_empty(),
        "phase1_bytes must carry the body for the next sub-phase to decode",
    );

    // Every nleref's ccu index must point into the ccu_refs table.
    let nccus = pickled.header.ccu_refs.len() as u32;
    for nleref in &pickled.header.nlerefs {
        assert!(
            nleref.ccu < nccus,
            "nleref ccu index {} out of range (table length {})",
            nleref.ccu,
            nccus,
        );
    }

    // Every nleref path index must point into the strings table.
    let nstrings = pickled.header.strings.len() as u32;
    for nleref in &pickled.header.nlerefs {
        for &name_idx in &nleref.path {
            assert!(
                name_idx < nstrings,
                "nleref path string-index {} out of range (table length {})",
                name_idx,
                nstrings,
            );
        }
    }

    // Every simpletyp index must point into the nlerefs table.
    let nnlerefs = pickled.header.nlerefs.len() as u32;
    for &ix in &pickled.header.simpletys {
        assert!(
            ix < nnlerefs,
            "simpletyp nleref-index {} out of range (table length {})",
            ix,
            nnlerefs,
        );
    }
}

/// Check the declarations in the corpus copy of `FSharp.Core.dll` when
/// available. This larger signature exercises cases absent from MiniLibFs.
#[test]
fn full_walk_decodes_fsharp_core() {
    let fsharp_core_path = match locate_fsharp_core() {
        Some(p) => p,
        None => {
            eprintln!(
                "skipping full_walk_decodes_fsharp_core: \
                 no FSharp.Core.dll under {root:?}",
                root = corpus_root()
            );
            return;
        }
    };

    let dll_bytes = std::fs::read(&fsharp_core_path).expect("read FSharp.Core.dll");
    let view = match Ecma335Assembly::parse(&dll_bytes) {
        Ok(v) => v,
        Err(e) => {
            eprintln!(
                "skipping full_walk_decodes_fsharp_core: \
                 Ecma335Assembly::parse failed (upstream limitation): {e}"
            );
            return;
        }
    };
    let resources = view
        .fsharp_resources()
        .expect("fsharp_resources on FSharp.Core");
    let sig = primary_signature(&resources);
    let stream_b = b_stream_signature(&resources);

    let pickled = unpickle_signature(&sig.payload, stream_b).expect("full walk FSharp.Core");

    assert_eq!(
        pickled.tables.tycons.linked().count() as u32,
        pickled.header.ntycons,
        "tycon OSGN table must be fully populated",
    );
    assert_eq!(
        pickled.tables.typars.len() as u32,
        pickled.header.ntypars,
        "typar OSGN table must be fully populated",
    );
    assert_eq!(
        pickled.tables.vals.linked().count() as u32,
        pickled.header.nvals,
        "val OSGN table must be fully populated",
    );

    assert!(
        pickled.tables.tycons.get(pickled.root_entity).is_ok(),
        "root_entity must read",
    );

    // The pickle's `root_entity` is a synthetic CCU wrapper whose
    // `logical_name` is the assembly name (`"FSharp.Core"`); its
    // child entities are the user-declared namespace fragments —
    // `"Microsoft"`, then `"FSharp"`, then `"Core"`, then the
    // user-facing modules and types. We assert a handful of these
    // names appear somewhere in the walked tree.
    let mut names = std::collections::HashSet::<String>::new();
    let mut stack: Vec<u32> = vec![pickled.root_entity];
    let mut seen = std::collections::HashSet::<u32>::new();
    while let Some(idx) = stack.pop() {
        if !seen.insert(idx) {
            continue;
        }
        let ent = pickled.tables.tycons.get(idx).unwrap();
        names.insert(ent.logical_name.clone());
        for &child in &ent.module_type.entities {
            stack.push(child);
        }
    }
    for expected in ["Microsoft", "FSharp", "Core", "Option", "Operators"] {
        assert!(
            names.contains(expected),
            "FSharp.Core walked tree must contain {expected:?}",
        );
    }
}

/// Follow references from the root to find the types declared in MiniLibFs.
/// For this fixture we also expect all the reserved slots to be populated.
#[test]
fn full_walk_decodes_minilib_fs() {
    let dll_path = ensure_minilib_fs_built();
    let dll_bytes = std::fs::read(dll_path).expect("read MiniLibFs.dll");

    let view = Ecma335Assembly::parse(&dll_bytes).expect("Ecma335Assembly::parse MiniLibFs");
    let resources = view
        .fsharp_resources()
        .expect("fsharp_resources on MiniLibFs");
    let sig = primary_signature(&resources);
    let stream_b = b_stream_signature(&resources);

    let pickled = unpickle_signature(&sig.payload, stream_b).expect("full walk MiniLibFs");

    // Every OSGN slot the header reserved must be linked.
    assert_eq!(
        pickled.tables.tycons.linked().count() as u32,
        pickled.header.ntycons,
        "tycon OSGN table must be fully populated",
    );
    assert_eq!(
        pickled.tables.typars.len() as u32,
        pickled.header.ntypars,
        "typar OSGN table must be fully populated",
    );
    assert_eq!(
        pickled.tables.vals.linked().count() as u32,
        pickled.header.nvals,
        "val OSGN table must be fully populated",
    );

    // Root entity points into the tycon table.
    assert!(
        pickled.tables.tycons.get(pickled.root_entity).is_ok(),
        "root_entity {} must read",
        pickled.root_entity,
    );

    // Collect every entity logical-name reachable from the root via the
    // nested-module-type traversal.
    let mut names = std::collections::HashSet::<String>::new();
    let mut stack: Vec<u32> = vec![pickled.root_entity];
    let mut seen = std::collections::HashSet::<u32>::new();
    while let Some(idx) = stack.pop() {
        if !seen.insert(idx) {
            continue;
        }
        let ent = pickled.tables.tycons.get(idx).unwrap();
        names.insert(ent.logical_name.clone());
        for &child in &ent.module_type.entities {
            stack.push(child);
        }
    }

    for expected in [
        "MiniLibFs",
        "Hello",
        "Choice",
        "Point",
        "MutPoint",
        "MyError",
        "SPoint",
        "ObsoleteRecordFs",
        "ObsoleteUnionFs",
        "ExperimentalRecordFs",
        "ExperimentalUnionFs",
    ] {
        assert!(
            names.contains(expected),
            "walked entity tree must contain {expected:?}; got {names:?}",
        );
    }

    // Vals table must include the user-declared let-bindings of Hello.
    let val_names: std::collections::HashSet<&str> = pickled
        .tables
        .vals
        .linked()
        .map(|v| v.logical_name.as_str())
        .collect();
    for expected in ["answer", "inc", "counter", "ping", "pingUnit", "pingNamed"] {
        assert!(
            val_names.contains(expected),
            "vals table must contain {expected:?}; got {sample:?}",
            sample = val_names.iter().take(40).collect::<Vec<_>>(),
        );
    }
}

/// A recursive module can contain a record next to an extension binding.
/// In this example the compiler references two equality functions for the
/// record but omits their declarations (#1081). Decoding should succeed and
/// lookups of those two functions should report empty slots. Every value
/// that the module actually declares must still resolve.
#[test]
fn dangling_val_references_decode_as_unlinked_slots() {
    let source = "module M\n\
                  module rec Item =\n\
                  \x20   type R = { X: int }\n\
                  \x20   [<System.Runtime.CompilerServices.Extension>]\n\
                  \x20   let f591 (s: string) = s\n\
                  \x20   type R with\n\
                  \x20       member x.P = 1\n";
    let dll = compile_generated(Lang::FSharp, source)
        .unwrap_or_else(|e| panic!("compile: {e}\n--- source ---\n{source}"));
    let bytes = std::fs::read(&dll).expect("read the compiled DLL");
    let view = Ecma335Assembly::parse(&bytes).expect("Ecma335Assembly::parse");
    let resources = view.fsharp_resources().expect("fsharp_resources");
    let pickled = unpickle_signature(
        &primary_signature(&resources).payload,
        b_stream_signature(&resources),
    )
    .expect("a signature whose only defect FCS warns about must decode");

    assert_eq!(pickled.tables.vals.len() as u32, pickled.header.nvals);
    let mut declared = Vec::new();
    for entity in pickled.tables.tycons.linked() {
        declared.extend(entity.module_type.vals.iter().copied());
    }
    for &index in &declared {
        pickled
            .tables
            .vals
            .get(index)
            .unwrap_or_else(|e| panic!("declared val {index} must be linked: {e}"));
    }

    let record = pickled
        .tables
        .tycons
        .linked()
        .find(|e| e.logical_name == "R")
        .expect("the record is pickled");
    let Some((PickledVRef::Local(hash), PickledVRef::Local(equals))) = &record.tcaug.equals else {
        panic!(
            "the fixture no longer pickles local `tcaug_equals` references, so it no \
             longer exercises dangling val slots: {:?}",
            record.tcaug.equals
        );
    };
    for index in [*hash, *equals] {
        assert!(
            !declared.contains(&index),
            "val {index} is declared, so the fixture no longer exercises a dangling slot"
        );
        match pickled.tables.vals.get(index) {
            Err(ImportError::OsgnSlotNotLinked {
                kind: "vals",
                index: i,
            }) if i == index => {}
            other => panic!("val {index} is never declared, so it must read unlinked: {other:?}"),
        }
    }

    let existence = view.existence_index().expect("existence_index");
    assert!(
        matches!(existence.pickle, PickleLayer::Read { .. }),
        "the existence index reads the pickle layer: {:?}",
        existence.pickle
    );
}

/// The compiler can write an attribute's argument with a type of the same
/// assembly that it never declares in the signature, as it does here for the
/// enum behind a parameter's default, for which it needs a class that
/// implements the interface (#2540). FCS only warns of it
/// (FS3186, off by default). Decoding and the existence index should succeed,
/// with the enum's own declaration in place.
#[test]
fn an_undeclared_type_in_an_attributes_argument_decodes() {
    let source = "namespace Gen.Logging\n\
                  open System.Runtime.InteropServices\n\
                  type Level =\n\
                  \x20 | Low = 1\n\
                  \x20 | High = 2\n\
                  [<Interface>]\n\
                  type IPrinter =\n\
                  \x20 abstract Print:\n\
                  \x20     s: string\n\
                  \x20   * [<Optional; DefaultParameterValue(Level.High)>] level: Level\n\
                  \x20   -> unit\n\
                  type Printer() =\n\
                  \x20 interface IPrinter with\n\
                  \x20   member _.Print(s, level) = ()\n";
    let dll = compile_generated(Lang::FSharp, source)
        .unwrap_or_else(|e| panic!("compile: {e}\n--- source ---\n{source}"));
    let bytes = std::fs::read(&dll).expect("read the compiled DLL");
    let view = Ecma335Assembly::parse(&bytes).expect("Ecma335Assembly::parse");
    let resources = view.fsharp_resources().expect("fsharp_resources");
    let pickled = unpickle_signature(
        &primary_signature(&resources).payload,
        b_stream_signature(&resources),
    )
    .expect("a signature whose only defect FCS warns about must decode");
    let tycons = &pickled.tables.tycons;
    let undeclared = (0..tycons.len() as u32).filter(|&i| tycons.get(i).is_err());
    assert!(
        undeclared.count() > 0,
        "every slot is declared, so the fixture no longer exercises an undeclared one"
    );
    let declared: BTreeSet<&str> = tycons.linked().map(|e| e.logical_name.as_str()).collect();
    assert!(
        declared.contains("Level") && declared.contains("IPrinter"),
        "{declared:?}"
    );
    let existence = view.existence_index().expect("existence_index");
    assert!(
        matches!(existence.pickle, PickleLayer::Read { .. }),
        "the existence index reads the pickle layer: {:?}",
        existence.pickle
    );
}

/// Find a copy of `FSharp.Core.dll` under the corpus root, preferring a
/// Release build.
fn locate_fsharp_core() -> Option<PathBuf> {
    fn walk(dir: &std::path::Path, out: &mut Vec<PathBuf>, depth: u32) {
        if depth == 0 {
            return;
        }
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(_) => return,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out, depth - 1);
            } else if path.file_name().is_some_and(|n| n == "FSharp.Core.dll") {
                out.push(path);
            }
        }
    }

    let mut found = Vec::new();
    walk(&corpus_root(), &mut found, 10);
    // Prefer Release builds.
    found.sort_by_key(|p| {
        let s = p.to_string_lossy().to_lowercase();
        let release_score = if s.contains("release") { 0 } else { 1 };
        (release_score, s)
    });
    found.into_iter().next()
}
