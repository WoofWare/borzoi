//! Hand-written edit scripts, which the incremental folds' differentials
//! (`resolve_incremental_diff.rs`, `infer_incremental_diff.rs`) run beside the
//! generated ones (`common::edit_script`), and `fold_field_census.rs` with
//! each field left out of the reuse comparison.
//!
//! A script is data: each snapshot of the project, written out as F# source,
//! one text per Compile item. It is for a [`FoldField`] whose kill would
//! otherwise rest on a seed's chance alignment of several productions, or on
//! a shape the generator cannot produce (a signature that disagrees with its
//! implementation: the generator renders each signature from its
//! implementation), and the census holds it to that field: it must kill the
//! field, under one property or both, and no other field.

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

/// Whether `src` is a file of a script that is for a file's syntax errors, the
/// only one that has any.
pub fn breaks(src: &str) -> bool {
    DIRECTED
        .iter()
        .filter(|script| script.field == FoldField::Damaged)
        .flat_map(|script| script.snapshots)
        .any(|snapshot| snapshot.contains(&src))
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
    // Making a record generic moves only its file's `PlacedTypes`: the
    // record's path, and so every export index, stay as they were, and its
    // arity is carried only by the placed type. The reader's `R0`, written
    // with no type arguments, resolves against the placed type, arity
    // included, so a cold fold answers it differently from a fold that reused
    // the reader.
    DirectedScript {
        name: "record_made_generic_under_a_bare_type_use",
        field: FoldField::PlacedTypes,
        paths: &["/p/M0.fs", "/p/M1.fs"],
        snapshots: &[
            &[
                "namespace Lib\ntype R0 = { F0 : int }\n",
                "namespace Lib\nmodule M1 =\n    let f2 (px : R0) = 0\n",
            ],
            &[
                "namespace Lib\ntype R0<'a> = { F0 : 'a }\n",
                "namespace Lib\nmodule M1 =\n    let f2 (px : R0) = 0\n",
            ],
        ],
    },
    // Leaving a stray `)` after a module's last declaration moves only its
    // file's `Damaged`: the text the parser recovers from holds no declaration
    // and spells no member's name. After the edit that file may declare what
    // its tree does not show, a `String` among them, so past an `open` of its
    // module a cold fold declines the library's `String.IsNullOrEmpty`, and the
    // call has no type; a fold that reused the reader keeps its `bool`.
    // The resolver's differential folds with no assemblies, so only the
    // inference's sees it.
    DirectedScript {
        name: "an_opened_module_gains_a_stray_token",
        field: FoldField::Damaged,
        paths: &["/p/M0.fs", "/p/M1.fs"],
        snapshots: &[
            &[
                "module M0\nlet inner = 0\n",
                "module M1\nopen System\nopen M0\nlet v = String.IsNullOrEmpty \"x\"\n",
            ],
            &[
                "module M0\nlet inner = 0\n)\n",
                "module M1\nopen System\nopen M0\nlet v = String.IsNullOrEmpty \"x\"\n",
            ],
        ],
    },
    // Switching an abbreviation from `System.ObsoleteAttribute` to
    // `Microsoft.FSharp.Core.StructAttribute` moves only its file's
    // `Contributions`, the flag that it may alias `[<Struct>]`. After the
    // switch the later record's `[<CLIMutable>]` may be `[<Struct>]`, so a
    // cold fold no longer knows the record keeps its name out of the
    // unqualified slot; a fold that reused the record's file still does.
    DirectedScript {
        name: "attribute_abbreviation_retargeted_to_struct",
        field: FoldField::Contributions,
        paths: &["/p/M0.fs", "/p/M1.fs"],
        snapshots: &[
            &[
                "module M0\ntype T0 = System.ObsoleteAttribute\n",
                "module M1\n[<CLIMutable>]\ntype R2 = { F2 : int }\n",
            ],
            &[
                "module M0\ntype T0 = Microsoft.FSharp.Core.StructAttribute\n",
                "module M1\n[<CLIMutable>]\ntype R2 = { F2 : int }\n",
            ],
        ],
    },
    // The next three scripts each edit a signature while its implementation
    // stays put, an ordinary mid-edit state the generator cannot produce: it
    // renders every signature from its implementation. Each edit swaps text
    // already in the signature, so its tokens, and with them the screen, the
    // exports and the contributions, stay equal.
    //
    // Swapping the two type lines across the signature's namespaces moves
    // only its `UnplacedTypePlaces`. Before, the signature places a type `T`
    // at `N` beside the earlier file's union, so the reader's `N.T.X` names
    // one of two types and a cold fold declines it; after, the signature's
    // `T` is at `Q`, and a cold fold commits to the case.
    DirectedScript {
        name: "signature_moves_a_type_out_of_the_readers_namespace",
        field: FoldField::UnplacedTypePlaces,
        paths: &["/p/M0.fs", "/p/M1.fsi", "/p/M1.fs", "/p/M2.fs"],
        snapshots: &[
            &[
                "namespace N\ntype T = X | Y\n",
                "namespace N\ntype T = { F : int }\nnamespace Q\ntype S = { G : int }\n",
                "namespace N\ntype S = { G : int }\nnamespace Q\ntype T = { F : int }\n",
                "module M2\nlet v = N.T.X\n",
            ],
            &[
                "namespace N\ntype T = X | Y\n",
                "namespace N\ntype S = { G : int }\nnamespace Q\ntype T = { F : int }\n",
                "namespace N\ntype S = { G : int }\nnamespace Q\ntype T = { F : int }\n",
                "module M2\nlet v = N.T.X\n",
            ],
        ],
    },
    // Renaming a headerless signature's record to its own field's name, and
    // the field to the record's, moves only its `UnplacedTypes`: a headerless
    // signature places none of its types, and the token set is unchanged.
    // After the edit an earlier file's `T` has a namesake whose place the
    // fold does not record (a headerless signature's types are at `M1`, but
    // the fold keeps no place for them), so a cold fold declines the
    // reader's qualified case `N.T.X`.
    DirectedScript {
        name: "headerless_signature_renames_a_type_to_a_namesake",
        field: FoldField::UnplacedTypes,
        paths: &["/p/M0.fs", "/p/M1.fsi", "/p/M1.fs", "/p/M2.fs"],
        snapshots: &[
            &[
                "namespace N\ntype T = X | Y\n",
                "type S = { T : int }\n",
                "type S = { T : int }\n",
                "module M2\nlet v = N.T.X\n",
            ],
            &[
                "namespace N\ntype T = X | Y\n",
                "type T = { S : int }\n",
                "type S = { T : int }\n",
                "module M2\nlet v = N.T.X\n",
            ],
        ],
    },
    // Swapping a record label with the name of a C#-style extension of
    // `System.String` that only the signature declares (a `.fsi` written ahead
    // of its implementation) moves only its `ExtensionNames`. The names a later file
    // receives ignore scope, so after the edit `ToUpper` is one, though the
    // reader never opens `M1`: a cold fold stamps the reader with the new
    // names and its inference declines `"s".ToUpper()`, while a fold that
    // reused the reader keeps the stale names.
    DirectedScript {
        name: "signature_only_extension_swapped_with_a_label",
        field: FoldField::ExtensionNames,
        paths: &["/p/M1.fsi", "/p/M1.fs", "/p/M2.fs"],
        snapshots: &[
            &[
                "module M1\ntype R = { ToUpper : int }\n\
                 [<System.Runtime.CompilerServices.Extension>]\ntype E =\n    \
                 [<System.Runtime.CompilerServices.Extension>]\n    \
                 static member Trim : s: string -> string\n",
                "module M1\ntype R = { ToUpper : int }\n",
                "module M2\nlet v = \"s\".ToUpper()\n",
            ],
            &[
                "module M1\ntype R = { Trim : int }\n\
                 [<System.Runtime.CompilerServices.Extension>]\ntype E =\n    \
                 [<System.Runtime.CompilerServices.Extension>]\n    \
                 static member ToUpper : s: string -> string\n",
                "module M1\ntype R = { ToUpper : int }\n",
                "module M2\nlet v = \"s\".ToUpper()\n",
            ],
        ],
    },
];
