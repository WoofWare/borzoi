//! Find-references on what a signature file declares, held to FCS.
//!
//! A later file names what a signature file declares through the signature,
//! and the search doesn't follow those uses, so a list for such a target
//! would leave them out. Each row is a project of `Q.fsi`, `Q.fs` and a
//! later `U.fs` that uses one kind of thing a signature can declare (a
//! value, a function, a type, a union case, a field, an exception, an active
//! pattern, a nested module, a member), and one row a local of `Q.fs`.
//! Asked at every place the row's name stands, in every file, without the
//! declaration, the handler must refuse or list exactly the uses FCS
//! reports of the symbol at that place. Which rows give a list is pinned.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use borzoi::handlers::references;
use borzoi::position::{offset_to_position, position_to_offset};
use borzoi::uri::UriExt as _;
use lsp_types::{
    PartialResultParams, ReferenceContext, ReferenceParams, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};

use crate::common::{
    FileUses, OracleRefScope, invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};

/// A row: what it shows, the name asked about, the three files, and
/// whether any place of the name may get a list.
struct Row {
    what: &'static str,
    name: &'static str,
    sig: &'static str,
    imp: &'static str,
    user: &'static str,
    listed: bool,
}

const ROWS: &[Row] = &[
    Row {
        what: "a value",
        name: "limit",
        sig: "module Q\nval limit : int\n",
        imp: "module Q\nlet limit = 3\n",
        user: "module U\nlet a = Q.limit + 1\n",
        listed: false,
    },
    Row {
        what: "a function",
        name: "twice",
        sig: "module Q\nval twice : int -> int\n",
        imp: "module Q\nlet twice x = x * 2\n",
        user: "module U\nlet a = Q.twice 3\n",
        listed: false,
    },
    Row {
        what: "a type",
        name: "Thing",
        sig: "module Q\ntype Thing =\n    { N: int }\n",
        imp: "module Q\ntype Thing =\n    { N: int }\nlet one : Thing = { N = 1 }\n",
        user: "module U\nlet t : Q.Thing = { Q.N = 2 }\n",
        listed: false,
    },
    Row {
        what: "a union case",
        name: "Circle",
        sig: "module Q\ntype Shape =\n    | Circle of float\n    | Square\n",
        imp: "module Q\ntype Shape =\n    | Circle of float\n    | Square\nlet c = Circle 1.0\n",
        user: "module U\nlet s = Q.Circle 2.0\n",
        listed: false,
    },
    Row {
        what: "a field",
        name: "Count",
        sig: "module Q\ntype Box =\n    { Count: int }\n",
        imp: "module Q\ntype Box =\n    { Count: int }\nlet b = { Count = 1 }\n",
        user: "module U\nlet c (b: Q.Box) = b.Count\n",
        listed: false,
    },
    Row {
        what: "an exception",
        name: "Oops",
        sig: "module Q\nexception Oops of string\n",
        imp: "module Q\nexception Oops of string\n",
        user: "module U\nlet f () : int = raise (Q.Oops \"x\")\n",
        listed: false,
    },
    // `Even` in the recognizer's own body is a local of `Q.fs`, whose uses
    // FCS counts apart from the case `U.fs` names, so it keeps a list.
    Row {
        what: "an active pattern",
        name: "Even",
        sig: "module Q\nval (|Even|Odd|) : int -> Choice<unit, unit>\n",
        imp: "module Q\nlet (|Even|Odd|) n = if n % 2 = 0 then Even else Odd\n",
        user: "module U\nlet p = match 3 with Q.Even -> 1 | Q.Odd -> 0\n",
        listed: true,
    },
    Row {
        what: "a nested module",
        name: "Inner",
        sig: "module Q\nmodule Inner =\n    val v : int\n",
        imp: "module Q\nmodule Inner =\n    let v = 1\n",
        user: "module U\nlet i = Q.Inner.v\n",
        listed: false,
    },
    Row {
        what: "a member",
        name: "Tick",
        sig: "module Q\ntype Counter =\n    new : unit -> Counter\n    member Tick : unit -> int\n",
        imp: "module Q\ntype Counter() =\n    member _.Tick() = 1\n",
        user: "module U\nlet n = Q.Counter().Tick()\n",
        listed: false,
    },
    Row {
        what: "a local of the implementation",
        name: "inner",
        sig: "module Q\nval limit : int\n",
        imp: "module Q\nlet limit =\n    let inner = 3\n    inner + 1\n",
        user: "module U\nlet a = Q.limit\n",
        listed: true,
    },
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

/// The offsets where `name` stands as a whole word in `text`.
fn places(text: &str, name: &str) -> Vec<usize> {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '\'';
    text.match_indices(name)
        .map(|(at, _)| at)
        .filter(|&at| {
            !text[..at].chars().next_back().is_some_and(word)
                && !text[at + name.len()..].chars().next().is_some_and(word)
        })
        .collect()
}

/// Every place of each row's name gets a refusal or exactly FCS's list, and
/// only the rows [`ROWS`] marks get any list.
#[test]
fn what_a_signature_declares_is_refused_or_listed_as_fcs_reads_it() {
    let mut wrong = Vec::new();
    for row in ROWS {
        let dir = tempfile::tempdir().unwrap();
        let sources: Vec<(PathBuf, String)> =
            [("Q.fsi", row.sig), ("Q.fs", row.imp), ("U.fs", row.user)]
                .iter()
                .map(|(name, text)| (dir.path().join(name), (*text).to_string()))
                .collect();
        let items: String = sources
            .iter()
            .map(|(path, _)| format!("    <Compile Include=\"{}\" />\n", path.display()))
            .collect();
        fs::write(
            dir.path().join("Sig.fsproj"),
            format!("<Project>\n  <ItemGroup>\n{items}  </ItemGroup>\n</Project>\n"),
        )
        .unwrap();
        for (path, src) in &sources {
            fs::write(path, src).unwrap();
        }
        let paths: Vec<&Path> = sources.iter().map(|(p, _)| p.as_path()).collect();
        let json =
            invoke_fcs_dump_project_with_refs(&paths, &[], OracleRefScope::SdkPlusExtra, &[], None);
        let fcs: Vec<FileUses> = parse_fcs_uses_project(&json, &sources);
        for file in &fcs {
            assert!(
                file.errors.is_empty(),
                "{}: FCS rejects {}: {:?}",
                row.what,
                file.path.display(),
                file.errors
            );
        }
        let index = |path: &Path| {
            sources
                .iter()
                .position(|(p, _)| p.file_name() == path.file_name())
                .expect("a project file")
        };
        let mut state = crate::common::state();
        for (path, src) in &sources {
            state
                .docs
                .insert(Uri::from_file_path(path).unwrap(), src.clone());
        }
        let mut any_list = false;
        for (f, (path, text)) in sources.iter().enumerate() {
            for at in places(text, row.name) {
                let uri = Uri::from_file_path(path).unwrap();
                let answer = references::handle(&mut state, params(&uri, text, at));
                let Ok(locations) = answer else { continue };
                any_list = true;
                // FCS's symbol at this place: the smallest record around it.
                let here = fcs
                    .iter()
                    .filter(|file| index(&file.path) == f)
                    .flat_map(|file| &file.uses)
                    .filter(|u| u.start <= at && at < u.end)
                    .min_by_key(|u| u.end - u.start);
                let Some(decl) = here.and_then(|u| u.decl.as_ref()) else {
                    wrong.push(format!(
                        "{}: {}:{at} listed, but FCS records no symbol there",
                        row.what,
                        path.display()
                    ));
                    continue;
                };
                let theirs: BTreeSet<(usize, usize, usize)> = fcs
                    .iter()
                    .flat_map(|file| file.uses.iter().map(move |u| (index(&file.path), u)))
                    .filter(|(_, u)| {
                        !u.is_from_definition
                            && u.decl.as_ref().is_some_and(|d| {
                                d.file.file_name() == decl.file.file_name()
                                    && (d.start, d.end) == (decl.start, decl.end)
                            })
                    })
                    .map(|(file, u)| (file, u.start, u.end))
                    .collect();
                let ours: Vec<(usize, usize, usize)> = locations
                    .iter()
                    .map(|l| {
                        let file = sources
                            .iter()
                            .position(|(p, _)| Uri::from_file_path(p).unwrap() == l.uri)
                            .expect("a location in the project");
                        let text = &sources[file].1;
                        (
                            file,
                            position_to_offset(text, l.range.start),
                            position_to_offset(text, l.range.end),
                        )
                    })
                    .collect();
                // A location matches a use when it is exactly the use's
                // range or exactly its last identifier.
                let matched: BTreeSet<&(usize, usize, usize)> = ours
                    .iter()
                    .filter_map(|(file, start, end)| {
                        theirs.iter().find(|(f, s, e)| {
                            f == file
                                && e == end
                                && start < end
                                && (s == start
                                    || (s < start
                                        && sources[*f].1[..*start].ends_with('.')
                                        && !sources[*f].1[*start..*end].contains('.')))
                        })
                    })
                    .collect();
                if matched.len() != ours.len() || matched.len() != theirs.len() {
                    wrong.push(format!(
                        "{}: at {}:{at}, listed {ours:?}, FCS has {theirs:?}",
                        row.what,
                        path.display()
                    ));
                }
            }
        }
        if any_list != row.listed {
            wrong.push(format!(
                "{}: a list was {}given",
                row.what,
                if any_list { "" } else { "never " }
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
