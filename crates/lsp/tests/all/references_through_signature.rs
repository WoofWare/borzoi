//! Find-references on what a signature file declares, held to FCS.
//!
//! A later file names what a signature file declares through the signature,
//! and the search doesn't follow those uses, so a list for such a target
//! would leave them out. Each row is a project of `Q.fsi`, `Q.fs` and a
//! later `U.fs` that uses one kind of thing a signature can declare (a
//! value, a function, a type, a union case, a field, an exception, an active
//! pattern, a nested module, a member, a static member, an operator declared
//! by its compiled name), and one row a local of `Q.fs`.
//! Asked at every place the row's name stands, and at every place F#
//! records the row's symbol however it's spelled there (`+` for
//! `op_Addition`), in every file, without the declaration, the handler must refuse or list exactly the uses FCS
//! reports of the symbol at that place, grouped by F#'s own equality of
//! symbols (`IsEffectivelySameAs`, which `fcs-dump symbol-numbers-check`
//! asks of the symbol at that place against every use), not by where
//! they're declared. Which rows give a
//! list is pinned.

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

use borzoi_spawn::BoundedCommand;
use serde_json::Value;

use crate::common::fcs_dump_command;

/// One use FCS reports: its file (an index into the row's files), its
/// range as byte offsets, whether it's the definition, its index among the
/// project's uses, and the indices of every use whose symbol F# calls the
/// same as its own.
struct FcsUse {
    file: usize,
    start: usize,
    end: usize,
    is_from_definition: bool,
    index: u64,
    same_as: BTreeSet<u64>,
}

/// The uses FCS reports over `sources` (checked as one project, in order),
/// by `fcs-dump symbol-numbers-check`. F# must accept the project.
fn fcs_uses(what: &str, sources: &[(PathBuf, String)]) -> Vec<FcsUse> {
    let output = BoundedCommand::new(fcs_dump_command("symbol-numbers-check"))
        .stdin_lines(sources.iter().map(|(p, _)| p.display().to_string()))
        .run()
        .unwrap_or_else(|e| panic!("{what}: run fcs-dump: {e}"));
    assert!(output.status.success(), "{what}: fcs-dump failed");
    let answer: Value = serde_json::from_slice(&output.stdout).expect("JSON");
    let errors = |d: &Value| -> Vec<Value> {
        d.as_array()
            .expect("diagnostics")
            .iter()
            .filter(|d| d["Severity"] == "Error")
            .cloned()
            .collect()
    };
    assert!(
        errors(&answer["Diagnostics"]).is_empty(),
        "{what}: F# rejects it"
    );
    let mut uses = Vec::new();
    for file in answer["Files"].as_array().expect("files") {
        assert!(
            errors(&file["Diagnostics"]).is_empty(),
            "{what}: F# rejects it"
        );
        let path = Path::new(file["Path"].as_str().expect("a path"));
        let index = sources
            .iter()
            .position(|(p, _)| p.file_name() == path.file_name())
            .expect("a project file");
        let text = &sources[index].1;
        let offset = |pos: &Value| {
            let line = pos["Line"].as_u64().expect("a line") as usize;
            let col = pos["Col"].as_u64().expect("a column") as usize;
            text.split_inclusive('\n')
                .take(line - 1)
                .map(str::len)
                .sum::<usize>()
                + col
        };
        for u in file["Uses"].as_array().expect("uses") {
            uses.push(FcsUse {
                file: index,
                start: offset(&u["Range"]["Start"]),
                end: offset(&u["Range"]["End"]),
                is_from_definition: u["IsFromDefinition"] == true,
                index: u["Index"].as_u64().expect("an index"),
                same_as: u["SameAs"]
                    .as_array()
                    .expect("indices")
                    .iter()
                    .map(|n| n.as_u64().expect("a number"))
                    .collect(),
            });
        }
    }
    uses
}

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
    Row {
        what: "an active pattern",
        name: "Even",
        sig: "module Q\nval (|Even|Odd|) : int -> Choice<unit, unit>\n",
        imp: "module Q\nlet (|Even|Odd|) n = if n % 2 = 0 then Even else Odd\n",
        user: "module U\nlet p = match 3 with Q.Even -> 1 | Q.Odd -> 0\n",
        listed: false,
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
        what: "a static member",
        name: "Twice",
        sig: "module Q\ntype Util =\n    new : unit -> Util\n    static member Twice : int -> int\n",
        imp: "module Q\ntype Util() =\n    static member Twice(x: int) = x * 2\n",
        user: "module U\nlet n = Q.Util.Twice 3\n",
        listed: false,
    },
    Row {
        what: "an operator the implementation declares by its compiled name",
        name: "op_Addition",
        sig: "module Q\nval (+) : int -> int -> int\n",
        imp: "module Q\nlet op_Addition (x: int) (y: int) = x - y\n",
        user: "module U\nopen Q\nlet a = 3 + 2\n",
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
        let fcs = fcs_uses(row.what, &sources);
        let mut state = crate::common::state();
        for (path, src) in &sources {
            state
                .docs
                .insert(Uri::from_file_path(path).unwrap(), src.clone());
        }
        // The row's symbol as F# records it: every record F# calls the same
        // as the one at the name's first place in `Q.fs`, or that calls that
        // one the same as itself.
        let first = places(row.imp, row.name)[0];
        let seed = fcs
            .iter()
            .filter(|u| u.file == 1 && u.start <= first && first < u.end)
            .min_by_key(|u| u.end - u.start)
            .unwrap_or_else(|| panic!("{}: FCS records nothing at the name", row.what));
        let group: Vec<&FcsUse> = fcs
            .iter()
            .filter(|u| seed.same_as.contains(&u.index) || u.same_as.contains(&seed.index))
            .collect();
        let mut asked = BTreeSet::new();
        let mut any_list = false;
        for (f, (path, text)) in sources.iter().enumerate() {
            // The places the name is spelled, and the last character of
            // every record of the symbol in this file, however F# spells it
            // there (`+` for `op_Addition`).
            let mut at_places: BTreeSet<usize> = places(text, row.name).into_iter().collect();
            at_places.extend(group.iter().filter(|u| u.file == f).map(|u| u.end - 1));
            if !at_places.is_empty() {
                asked.insert(f);
            }
            for at in at_places {
                let uri = Uri::from_file_path(path).unwrap();
                let answer = references::handle(&mut state, params(&uri, text, at));
                let Ok(locations) = answer else { continue };
                any_list = true;
                // FCS's symbol at this place: the smallest record around it,
                // and every record F# calls the same as it, asked of that
                // record directly, as F#'s equality isn't transitive.
                let Some(here) = fcs
                    .iter()
                    .filter(|u| u.file == f && u.start <= at && at < u.end)
                    .min_by_key(|u| u.end - u.start)
                else {
                    wrong.push(format!(
                        "{}: {}:{at} listed, but FCS records no symbol there",
                        row.what,
                        path.display()
                    ));
                    continue;
                };
                let theirs: BTreeSet<(usize, usize, usize)> = fcs
                    .iter()
                    .filter(|u| !u.is_from_definition && here.same_as.contains(&u.index))
                    .map(|u| (u.file, u.start, u.end))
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
        // What a signature declares is asked about in all three files; the
        // local, in its own.
        let all_files = if row.listed {
            BTreeSet::from([1])
        } else {
            BTreeSet::from([0, 1, 2])
        };
        if asked != all_files {
            wrong.push(format!("{}: asked only in files {asked:?}", row.what));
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
