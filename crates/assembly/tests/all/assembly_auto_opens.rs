//! Check the implicit opens that FSharp.Core brings into scope in every file.
//! The test compares the paths and their order, because a later open can hide
//! a name introduced by an earlier one.
//!
//! The .NET 10 SDK in the Nix development shell builds `tools/fcs-dump`.
//! We read the copy of `FSharp.Core.dll` in its output directory.

use borzoi_assembly::{Ecma335Assembly, EcmaView, ImportError};

use crate::common::{
    emit_metadata_fixture, ensure_fsharp_core_dll, ensure_minilib_built, ensure_minilib_fs_built,
};

fn view_of(path: &std::path::Path) -> Ecma335Assembly {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("read {path:?}: {e}"));
    Ecma335Assembly::parse(&bytes).unwrap_or_else(|e| panic!("parse {path:?}: {e:?}"))
}

/// The genuine shipped FSharp.Core carries the full assembly-level AutoOpen
/// set, in this manifest order (verified independently via
/// `System.Reflection.Metadata` over the same DLL). Note the mix: most name
/// a **namespace**, but `…LanguagePrimitives.IntrinsicOperators` and the
/// TaskBuilder/QueryRun priority entries name **modules** — the trait returns
/// the dotted paths verbatim; namespace-vs-module classification is the
/// consumer's (sema's) job.
#[test]
fn fsharp_core_assembly_auto_opens_exact_ordered_list() {
    let view = view_of(&ensure_fsharp_core_dll());
    let auto_opens = view
        .assembly_auto_opens()
        .expect("FSharp.Core manifest attributes must decode");
    assert_eq!(
        auto_opens,
        [
            "Microsoft.FSharp",
            "Microsoft.FSharp.Core.LanguagePrimitives.IntrinsicOperators",
            "Microsoft.FSharp.Core",
            "Microsoft.FSharp.Collections",
            "Microsoft.FSharp.Control",
            "Microsoft.FSharp.Control.TaskBuilderExtensions.LowPriority",
            "Microsoft.FSharp.Control.TaskBuilderExtensions.LowPlusPriority",
            "Microsoft.FSharp.Control.TaskBuilderExtensions.MediumPriority",
            "Microsoft.FSharp.Control.TaskBuilderExtensions.HighPriority",
            "Microsoft.FSharp.Linq.QueryRunExtensions.LowPriority",
            "Microsoft.FSharp.Linq.QueryRunExtensions.HighPriority",
        ]
        .map(String::from)
    );
}

/// A C# assembly has no `[<assembly: AutoOpen>]` (the attribute type is
/// FSharp.Core's) — the list is empty, not an error.
#[test]
fn csharp_assembly_has_no_auto_opens() {
    let view = view_of(ensure_minilib_built());
    assert_eq!(view.assembly_auto_opens().unwrap(), Vec::<String>::new());
}

/// An F# assembly that declares only *module-level* `[<AutoOpen>]` (MiniLibFs
/// has one) contributes nothing at assembly level: the manifest list is
/// exactly the `[<assembly: AutoOpen("…")>]` occurrences, not the per-module
/// markers (`Entity::is_auto_open` carries those).
#[test]
fn fsharp_module_level_auto_open_does_not_leak_into_assembly_list() {
    let view = view_of(ensure_minilib_fs_built());
    assert_eq!(view.assembly_auto_opens().unwrap(), Vec::<String>::new());
}

/// F# opens what an attribute names even if the attribute also sets an enum property,
/// whose size we don't know. That can hide other names, so the list has to say that it
/// isn't complete.
#[test]
fn an_auto_open_that_cannot_be_decoded_is_an_error() {
    let bytes = emit_metadata_fixture("auto_open_with_an_enum_argument");
    let view = Ecma335Assembly::parse(&bytes).expect("parse the image");
    let auto_opens = view.assembly_auto_opens();
    assert!(
        matches!(auto_opens, Err(ImportError::UnknownCustomAttribute { .. })),
        "{auto_opens:?}"
    );
}
