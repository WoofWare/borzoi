//! What an `open` of a module with a signature file brings in, over the signatures
//! of F#'s own source (`BORZOI_CORPUS`): our list has to have every name that F#
//! has.
//!
//! An earlier name keeps its answer after the `open` if it isn't in the list, so a
//! name that is missing there can make that answer wrong. One that F# doesn't bring
//! in only costs answers.
//!
//! Each signature is checked by itself. F# then doesn't find the types of the files
//! before it, which costs no name ([`check_list`]).

use std::path::{Path, PathBuf};

use crate::common::invoke_fcs_dump;
use borzoi_cst::parser::parse_sig_with_symbols;
use borzoi_cst::syntax::{AstNode, SigFile};
use borzoi_oracle_harness::par_map::par_map;
use borzoi_sema::SyntaxRecovery;
use borzoi_sema::test_support::signature_opened_names;

/// A signature's names.
pub(crate) struct List {
    /// How many names F# has.
    pub(crate) names: usize,
    /// Those that our list doesn't have, each with the file.
    pub(crate) missing: Vec<String>,
}

/// Compare our list for the signature file `path` with F#'s (`opened-names` of
/// `fcs-dump`). `None` if our parser finds an error in the file: it has no list then.
pub(crate) fn check_list(path: &Path, text: &str) -> Option<List> {
    #[derive(serde::Deserialize)]
    struct Reply {
        #[serde(rename = "Names")]
        names: Vec<String>,
    }
    // The symbols of a script, which is how F# checks the file here.
    let symbols = ["INTERACTIVE", "EDITING"].map(str::to_string);
    let parsed = parse_sig_with_symbols(text, &symbols.into_iter().collect());
    let recovery = SyntaxRecovery::of(&parsed);
    let signature = SigFile::cast(parsed.root).expect("a signature file");
    let ours = signature_opened_names(&signature, &recovery)?;
    let reply = invoke_fcs_dump("opened-names", path);
    let theirs: Reply = serde_json::from_str(&reply).expect("opened-names reply");
    let missing = theirs.names.iter().filter(|name| !ours.contains(*name));
    Some(List {
        names: theirs.names.len(),
        missing: missing
            .map(|name| format!("{}: {name}", path.display()))
            .collect(),
    })
}

fn signatures_under(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir).expect("read the corpus");
    for path in entries.map(|entry| entry.expect("a corpus entry").path()) {
        if path.is_dir() {
            signatures_under(&path, out);
        } else if path.extension().is_some_and(|e| e == "fsi") {
            out.push(path);
        }
    }
}

#[test]
#[ignore = "corpus sweep: needs BORZOI_CORPUS + builds fcs-dump; run with --ignored under nix develop"]
fn a_signature_lists_every_name_that_an_open_brings_in() {
    let Some(root) = std::env::var_os("BORZOI_CORPUS") else {
        eprintln!("BORZOI_CORPUS unset; skipping the sweep over signatures.");
        return;
    };
    let mut paths = Vec::new();
    signatures_under(Path::new(&root), &mut paths);
    paths.sort();
    let lists = par_map(paths.len(), |i| {
        let text = std::fs::read_to_string(&paths[i]).ok()?;
        check_list(&paths[i], &text)
    });
    let checked: Vec<&List> = lists.iter().flatten().collect();
    let names: usize = checked.iter().map(|list| list.names).sum();
    let missing: Vec<&str> = checked
        .iter()
        .flat_map(|list| list.missing.iter().map(String::as_str))
        .collect();
    eprintln!(
        "{} signatures, {} with a list: {names} names, {} not listed",
        paths.len(),
        checked.len(),
        missing.len()
    );
    assert!(missing.is_empty(), "not listed:\n{}", missing.join("\n"));
    assert!(names > 5_000, "only {names} names");
}
