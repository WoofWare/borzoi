//! `fcs-dump`'s numbering of symbols (`SymbolNumbers`), which the whole-list
//! check groups records by, against the plainest reading of F#'s equality.
//!
//! The numbering compares a use only with the declarations that could be
//! meant by one of its names: its own, and the type its constructor belongs
//! to or its abbreviation names. `fcs-dump symbol-numbers-check` prints, for
//! every use of a project, those numbers beside the numbers a comparison of
//! every pair gives (`IsEffectivelySameAs` between the use and each numbered
//! declaration). They must agree on each project here, which hold
//! abbreviations (of abbreviations, of generic types, written with a path),
//! constructors (primary, explicit, of a struct, through an abbreviation),
//! generic types, union cases named like their type, and module values.

use std::path::PathBuf;
use std::time::Duration;

use borzoi_corpus_diff::fcs_dump_command;
use serde_json::Value;

/// How long a project check may take, even on a busy machine.
const TIMEOUT: Duration = Duration::from_secs(600);

/// Each project: a name, and its files (name, text) in Compile order.
const PROJECTS: &[(&str, &[(&str, &str)])] = &[
    (
        "abbreviations",
        &[
            (
                "Lib.fs",
                "module Lib\n\
                 type T(n: int) =\n    member _.N = n\n\
                 type A = T\n\
                 type B = A\n\
                 let a = A 1\n\
                 let b = B 2\n\
                 let c : A = T 3\n\
                 let d = new A(4)\n\
                 type G<'x>(x: 'x) =\n    member _.X = x\n\
                 type GI = G<int>\n\
                 let g = GI 5\n",
            ),
            (
                "Use.fs",
                "module Use\n\
                 type P = Lib.T\n\
                 let p = P 6\n\
                 let q : Lib.B = Lib.A 7\n",
            ),
        ],
    ),
    (
        "constructors",
        &[(
            "Lib.fs",
            "module Lib\n\
             type C(n: int) =\n    new () = C(0)\n    member _.N = n\n\
             [<Struct>]\n\
             type S =\n    val V : int\n    new (v) = { V = v }\n\
             type E =\n    val V : int\n    new (v) = { V = v }\n    new () = { V = 0 }\n\
             let c = C ()\n\
             let c2 = C 1\n\
             let s = S 2\n\
             let e = E ()\n\
             let e2 = new E(3)\n",
        )],
    ),
    (
        "generics, unions and modules",
        &[
            (
                "Lib.fs",
                "module Lib\n\
                 type G<'a>(x: 'a) =\n    member _.X = x\n\
                 type U =\n    | U of int\n    | V\n\
                 type R = { R : int }\n\
                 module M =\n    let f x = x + 1\n    let G = 3\n\
                 let g = G 1\n\
                 let h = G<string> \"s\"\n\
                 let u = U 2\n\
                 let v = match u with U n -> n | V -> 0\n\
                 let r = { R = M.f M.G }\n",
            ),
            (
                "Use.fs",
                "module Use\n\
                 open Lib\n\
                 let w = G 4\n\
                 let x = M.f 5\n\
                 let y : U = V\n",
            ),
        ],
    ),
];

/// Every use's numbers agree with a comparison of every pair, and the
/// projects reach a use with one number and one with two.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn symbol_numbers_agree_with_a_comparison_of_every_pair() {
    let mut wrong = Vec::new();
    let (mut numbered, mut several) = (0, 0);
    for (project, files) in PROJECTS {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths: Vec<PathBuf> = files
            .iter()
            .map(|(name, text)| {
                let path = dir.path().join(name);
                std::fs::write(&path, text).expect("write a source");
                path
            })
            .collect();
        let output = borzoi_spawn::BoundedCommand::new(
            fcs_dump_command("symbol-numbers-check")
                .unwrap_or_else(|e| panic!("locate fcs-dump: {e}")),
        )
        .stdin_lines(paths.iter().map(|p| p.display().to_string()))
        .timeout(TIMEOUT)
        .run()
        .unwrap_or_else(|e| panic!("{project}: run fcs-dump: {e}"));
        assert!(
            output.status.success(),
            "{project}: fcs-dump failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let answer: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|e| panic!("{project}: the answer is JSON: {e}"));
        let checked = answer["Files"].as_array().expect("files");
        for file in checked {
            let errors: Vec<&Value> = file["Diagnostics"]
                .as_array()
                .expect("diagnostics")
                .iter()
                .filter(|d| d["Severity"] == "Error")
                .collect();
            assert!(errors.is_empty(), "{project}: F# rejects it: {errors:?}");
            for u in file["Uses"].as_array().expect("uses") {
                let numbers = &u["Numbers"];
                match numbers.as_array().map(Vec::len) {
                    Some(1) => numbered += 1,
                    Some(n) if n > 1 => several += 1,
                    _ => {}
                }
                if *numbers != u["Pairwise"] {
                    wrong.push(format!(
                        "{project}: {} at {}: numbered {numbers}, every pair gives {}",
                        u["SymbolName"], u["Range"], u["Pairwise"]
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(
        numbered > 0 && several > 0,
        "{numbered} numbered, {several} with several"
    );
}
