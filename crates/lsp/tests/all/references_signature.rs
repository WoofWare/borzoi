//! Find-references for a symbol a signature file may declare: every list is
//! F#'s whole list, from every cursor.
//!
//! A later file names what a signature file declares through the signature,
//! and FCS keys such a use by the signature's declaration; the
//! implementation file's own uses it keys by the implementation's. Both are
//! one symbol to a user, so a list is held to the uses keyed by either. The
//! search does not follow a signature, so the server refuses
//! ([`UsesUnknown::ThroughSignature`], [`UsesUnknown::SignatureFile`])
//! wherever a later file may name the target through one, and lists only a
//! target it proves private to its implementation file: a local no other
//! file can name, or one the signature file never spells.
//!
//! Each fixture ([`FIXTURES`]) is a project FCS checks without an error.
//! The server is asked, without the declaration, at the last character of
//! every record FCS reports in a source (declarations and uses alike), and:
//! - a list must be exactly FCS's uses of the record's symbol, both
//!   declarations joined;
//! - a refusal makes no claim.
//!
//! What each cursor came to is pinned exactly in
//! `tests/manifests/references_signature.txt`, so a list proved private, or
//! a refusal, that moves is seen.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use borzoi::handlers::references::{self, UsesUnknown};
use borzoi::position::{offset_to_position, position_to_offset};
use borzoi::uri::UriExt as _;
use borzoi_oracle_harness::manifest::{Manifest, check};
use lsp_types::{
    PartialResultParams, ReferenceContext, ReferenceParams, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};
use serde_json::json;
use tempfile::TempDir;

use crate::common::{FileUses, fcs_dump_batch_child, parse_fcs_uses_project};

/// Each fixture: its name, and its files in Compile order.
const FIXTURES: &[(&str, &[(&str, &str)])] = &[
    (
        "module values",
        &[
            (
                "A.fsi",
                "module A\n// hidden is not exported\nval limit: int\nval hiddenToo: int\n",
            ),
            (
                "A.fs",
                "module A\nlet limit = 3\nlet hidden = 4\nlet hiddenToo = hidden\nlet f q = limit + q\n\
                 type T = { Fld: int }\ntype U = Case1 | Case2 of v: int\nlet t = { Fld = f 1 }\n\
                 let u = Case2(v = 2)\nlet g = (fun w -> w + 1) limit\n\
                 let h () =\n    let limit = 2\n    limit\n",
            ),
            ("B.fs", "module B\nlet a = A.limit + A.hiddenToo\n"),
            ("C.fs", "module C\nlet c = B.a + A.limit\n"),
        ],
    ),
    (
        "a class",
        &[
            (
                "A.fsi",
                "module A\ntype C =\n  new: seed: int -> C\n  member Run: int -> int\n  \
                 member Named: x: int -> int\n",
            ),
            (
                "A.fs",
                "module A\ntype C(seed: int) =\n  let secret k = k + seed\n  \
                 override _.ToString() = \"c\"\n  member _.Run (y: int) = secret y\n  \
                 member _.Named (x: int) = List.map (fun w -> w + x) [ 1 ] |> List.head\n  \
                 member _.Hidden (z: int) = z\n",
            ),
            (
                "B.fs",
                "module B\nlet c = A.C(seed = 1)\nlet s = c.ToString()\nlet r = c.Run 1 + c.Named(x = 2)\n",
            ),
        ],
    ),
    (
        "types",
        &[
            (
                "A.fsi",
                "module A\ntype T = { Fld: int }\ntype U =\n  | Case1\n  | Case2 of v: int\n\
                 type Abs\nval make: unit -> Abs\nval read: Abs -> int\n",
            ),
            (
                "A.fs",
                "module A\ntype T = { Fld: int }\ntype U =\n  | Case1\n  | Case2 of v: int\n\
                 type Abs = { Secret: int }\nlet make () = { Secret = 1 }\nlet read a = a.Secret\n",
            ),
            (
                "B.fs",
                "module B\nlet t: A.T = { Fld = 1 }\nlet u = A.Case2(v = 3)\n\
                 let x = A.read (A.make ())\nlet isOne = match u with A.Case1 -> true | _ -> t.Fld = 1\n",
            ),
        ],
    ),
    (
        "a namespace",
        &[
            ("A.fsi", "namespace N\nmodule M =\n  val v: int\n"),
            (
                "A.fs",
                "namespace N\nmodule M =\n  let v = 1\n  let w = v + 1\n",
            ),
            ("B.fs", "module B\nlet b = N.M.v\n"),
        ],
    ),
];

fn params(uri: &Uri, text: &str, byte: usize) -> ReferenceParams {
    ReferenceParams {
        text_document_position: TextDocumentPositionParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            position: offset_to_position(text, byte),
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
        context: ReferenceContext {
            include_declaration: false,
        },
    }
}

/// A source's file name.
fn name_of(path: &Path) -> String {
    path.file_name()
        .expect("a source has a name")
        .to_string_lossy()
        .into_owned()
}

/// A declaration, as its file's name and range.
type Site = (String, usize, usize);

/// What a declaration declares, as FCS names it: its full name, where FCS
/// gives one, and its kind.
type Declares = (Option<String>, Option<String>);

/// FCS's symbols: for each declaration, the representative of the symbol it
/// declares, the two declarations of one a signature file declares joined
/// where FCS keys the implementation's definition by the signature's
/// declaration, or the files pair by name and the two declare one full name
/// of one kind (a local's full name is its own name alone, so a local is
/// never joined with a module's value of its name).
fn symbols(fcs: &[FileUses]) -> BTreeMap<Site, Site> {
    let mut root: BTreeMap<Site, Site> = BTreeMap::new();
    let mut declared: BTreeMap<Site, Declares> = BTreeMap::new();
    for file in fcs {
        for u in file.uses.iter().filter(|u| u.is_from_definition) {
            if let Some(d) = &u.decl
                && d.file.file_name() == file.path.file_name()
                && (d.start, d.end) == (u.start, u.end)
            {
                let site = (name_of(&file.path), u.start, u.end);
                declared.insert(site.clone(), (u.full_name.clone(), u.kind.clone()));
                root.insert(site.clone(), site);
            }
        }
    }
    fn find(root: &BTreeMap<Site, Site>, mut site: Site) -> Site {
        while let Some(parent) = root.get(&site).filter(|p| **p != site) {
            site = parent.clone();
        }
        site
    }
    let join = |root: &mut BTreeMap<Site, Site>, a: Site, b: Site| {
        let (a, b) = (find(root, a), find(root, b));
        if a != b {
            root.insert(a, b);
        }
    };
    for file in fcs {
        for u in file.uses.iter().filter(|u| u.is_from_definition) {
            let here = (name_of(&file.path), u.start, u.end);
            if let Some(d) = &u.decl
                && d.file.extension().is_some_and(|e| e == "fsi")
                && declared.contains_key(&here)
            {
                join(&mut root, (name_of(&d.file), d.start, d.end), here);
            }
        }
    }
    let sites: Vec<(Site, Declares)> = declared.into_iter().collect();
    for (sig, of) in sites.iter().filter(|(s, _)| s.0.ends_with(".fsi")) {
        let stem = sig.0.trim_end_matches(".fsi");
        for (imp, other) in &sites {
            if imp.0 == format!("{stem}.fs") && of.0.is_some() && other == of {
                join(&mut root, sig.clone(), imp.clone());
            }
        }
    }
    let keys: Vec<Site> = root.keys().cloned().collect();
    keys.into_iter()
        .map(|site| {
            let r = find(&root, site.clone());
            (site, r)
        })
        .collect()
}

/// The name a manifest line gives a refusal.
fn reason_name(why: &UsesUnknown) -> &'static str {
    match why {
        UsesUnknown::Symbol(_) => "hover's reason",
        UsesUnknown::NoName => "no name",
        UsesUnknown::NoText => "no text",
        UsesUnknown::UndecidedDefines => "undecided defines",
        UsesUnknown::NotAnalysed => "not analysed",
        UsesUnknown::PossibleLabel => "possible label",
        UsesUnknown::ThroughSignature { .. } => "through a signature",
        UsesUnknown::SignatureFile => "signature file",
    }
}

#[test]
fn every_list_is_fcs_whole_list_for_a_symbol_a_signature_may_declare() {
    let mut oracle = fcs_dump_batch_child("uses-project-batch");
    let mut lines = Vec::new();
    let mut wrong = Vec::new();
    let mut kept_in_a_paired_file = 0usize;
    for (fixture, files) in FIXTURES {
        let tmp = TempDir::new().unwrap();
        let sources: Vec<(PathBuf, String)> = files
            .iter()
            .map(|(name, text)| (tmp.path().join(name), text.to_string()))
            .collect();
        let items: String = files
            .iter()
            .map(|(name, _)| format!("<Compile Include=\"{name}\" />"))
            .collect();
        fs::write(
            tmp.path().join("P.fsproj"),
            format!("<Project><ItemGroup>{items}</ItemGroup></Project>"),
        )
        .unwrap();
        for (path, text) in &sources {
            fs::write(path, text).unwrap();
        }
        let paths: Vec<String> = sources
            .iter()
            .map(|(p, _)| p.display().to_string())
            .collect();
        let response = oracle.request(&json!({ "paths": paths }).to_string());
        let fcs = parse_fcs_uses_project(&response, &sources);
        for file in &fcs {
            assert!(
                file.errors.is_empty(),
                "{fixture}: FCS rejects {}: {:?}",
                file.path.display(),
                file.errors
            );
        }
        let roots = symbols(&fcs);
        // FCS's uses of each symbol, by file name and end.
        let mut uses: BTreeMap<Site, BTreeSet<(String, usize)>> = BTreeMap::new();
        for file in &fcs {
            for u in file.uses.iter().filter(|u| !u.is_from_definition) {
                if let Some(d) = &u.decl
                    && let Some(root) = roots.get(&(name_of(&d.file), d.start, d.end))
                {
                    uses.entry(root.clone())
                        .or_default()
                        .insert((name_of(&file.path), u.end));
                }
            }
        }

        let mut state = crate::common::state().with_ownership_ceiling(tmp.path());
        for (path, text) in &sources {
            state
                .docs
                .insert(Uri::from_file_path(path).unwrap(), text.clone());
        }
        for file in &fcs {
            let (path, text) = sources
                .iter()
                .find(|(p, _)| p.file_name() == file.path.file_name())
                .expect("FCS reports a source");
            let uri = Uri::from_file_path(path).unwrap();
            for u in &file.uses {
                let Some(d) = &u.decl else { continue };
                let Some(root) = roots.get(&(name_of(&d.file), d.start, d.end)) else {
                    continue;
                };
                let Some(last) = text[u.start..u.end].char_indices().last() else {
                    continue;
                };
                let byte = u.start + last.0;
                let expected = uses.get(root).cloned().unwrap_or_default();
                let answer = references::handle(&mut state, params(&uri, text, byte));
                let place = format!(
                    "{fixture}, {}:{}-{} {:?}{}",
                    name_of(path),
                    u.start,
                    u.end,
                    &text[u.start..u.end],
                    if u.is_from_definition {
                        " (declaration)"
                    } else {
                        ""
                    }
                );
                let outcome = match &answer {
                    Ok(locations) => {
                        let listed: BTreeSet<(String, usize)> = locations
                            .iter()
                            .map(|l| {
                                let at = l.uri.to_file_path().unwrap();
                                let text = &sources
                                    .iter()
                                    .find(|(p, _)| p.file_name() == at.file_name())
                                    .expect("a location in a source")
                                    .1;
                                (name_of(&at), position_to_offset(text, l.range.end))
                            })
                            .collect();
                        if listed != expected {
                            wrong.push(format!(
                                "{place}: listed {listed:?}, FCS reports {expected:?}"
                            ));
                        }
                        let paired = sources
                            .iter()
                            .any(|(p, _)| *p == path.with_extension("fsi"));
                        if paired && !path.extension().is_some_and(|e| e == "fsi") {
                            kept_in_a_paired_file += 1;
                        }
                        format!("list of {}", locations.len())
                    }
                    Err(why) => {
                        if let UsesUnknown::ThroughSignature { signature } = why {
                            assert_eq!(
                                signature.file_name(),
                                Some(std::ffi::OsStr::new("A.fsi")),
                                "{place}: the refusal names the signature file"
                            );
                        }
                        format!("refused: {}", reason_name(why))
                    }
                };
                lines.push(format!("{place}\t{outcome}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} lists are not F#'s whole list:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    // The property is not met by refusing everything in a file with a
    // signature: privacy is proved somewhere.
    assert!(
        kept_in_a_paired_file > 0,
        "a list is given from a file a signature file pairs with"
    );
    lines.sort();
    lines.dedup();
    check(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/manifests/references_signature.txt"),
        &Manifest::from_entries(lines).expect("each cursor is one distinct line"),
        "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --test all references_signature::",
    );
}
