//! Decode the full signature in the copy of `FSharp.Core.dll` that ships
//! with `tools/fcs-dump`. This test also runs when the F# source checkout
//! contains no built assemblies.
//!
//! The Nix development shell provides the .NET 10 SDK needed to build
//! `tools/fcs-dump`.

use borzoi_assembly::{
    Ecma335Assembly, EcmaView, FSharpResource, ResourceKind, unpickle_signature,
};

use crate::common::ensure_fsharp_core_dll;

fn primary(rs: &[FSharpResource]) -> &FSharpResource {
    rs.iter()
        .find(|r| {
            matches!(
                r.kind,
                ResourceKind::SignatureData
                    | ResourceKind::SignatureCompressedData
                    | ResourceKind::SignatureDataFSharpCore
            )
        })
        .expect("no primary signature resource on FSharp.Core")
}

fn b_stream(rs: &[FSharpResource]) -> Option<&[u8]> {
    rs.iter()
        .find(|r| {
            matches!(
                r.kind,
                ResourceKind::SignatureDataB | ResourceKind::SignatureCompressedDataB
            )
        })
        .map(|r| r.payload.as_slice())
}

/// This signature exercises repeated declarations of a type parameter in
/// `IResumableStateMachine` and expressions inside attribute arguments.
/// For example, the compiler stores the operator in `[<AttributeUsage(A ||| B)>]`
/// alongside the evaluated constant.
#[test]
fn unpickles_real_fsharp_core_end_to_end() {
    let dll = ensure_fsharp_core_dll();
    let bytes = std::fs::read(&dll).unwrap_or_else(|e| panic!("read {dll:?}: {e}"));
    let view = Ecma335Assembly::parse(&bytes).expect("Ecma335Assembly::parse FSharp.Core");
    let resources = view
        .fsharp_resources()
        .expect("fsharp_resources on FSharp.Core");
    let sig = primary(&resources);
    let stream_b = b_stream(&resources);

    let ccu = unpickle_signature(&sig.payload, stream_b)
        .expect("unpickle real FSharp.Core signature end-to-end");

    // Sanity: a real FSharp.Core has hundreds of tycons and vals, and every
    // reserved OSGN slot must be densely populated (the walker hard-errors on
    // an unlinked tycon, typar or anon-info slot in `finalize`, so reaching here
    // already proves those; an unlinked val slot decodes, so the last assertion
    // checks it).
    assert!(
        ccu.tables.tycons.linked().count() > 50,
        "expected >50 tycons; got {}",
        ccu.tables.tycons.linked().count()
    );
    assert!(
        ccu.tables.vals.len() > 200,
        "expected >200 vals; got {}",
        ccu.tables.vals.len()
    );
    assert_eq!(
        ccu.tables.tycons.linked().count() as u32,
        ccu.header.ntycons
    );
    assert_eq!(ccu.tables.typars.len() as u32, ccu.header.ntypars);
    assert_eq!(ccu.tables.vals.linked().count() as u32, ccu.header.nvals);
}
