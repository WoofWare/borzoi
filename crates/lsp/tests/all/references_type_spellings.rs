//! Find-references on a project's type, held to FCS over the ways F# lets a
//! type's name be written (#2483).
//!
//! The handler lists a type's uses only where every identifier whose lookup
//! key is the type's (F#'s `LookupTypeNameNoArity`: without backticks, then
//! without a final `` `digits ``, and the short form of an attribute) has a
//! definite record of the resolver; it refuses a type declared in backticks
//! or whose name starts with `op_`. Each row is a one-file project that
//! declares a type and uses it written one way. Asked at the declaration,
//! without it, the handler must either refuse or list exactly the uses FCS
//! reports whose declaration is the type's. Which rows refuse is pinned, so
//! a row that starts or stops refusing fails.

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

/// `text` from its first character that is neither blank nor in a comment
/// (`// …` to the line's end, `(* … *)`).
fn after_blanks_and_comments(mut text: &str) -> &str {
    loop {
        let trimmed = text.trim_start();
        if let Some(rest) = trimmed.strip_prefix("//") {
            text = rest.split_once('\n').map_or("", |(_, after)| after);
        } else if let Some(rest) = trimmed.strip_prefix("(*") {
            text = rest.split_once("*)").map_or("", |(_, after)| after);
        } else {
            return trimmed;
        }
    }
}

/// What a row's answer must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// A list, equal to FCS's.
    List,
    /// A refusal.
    Refused,
}

/// A row: what it shows, the declaring file's source (the declared name is
/// marked `«…»`), a later file's source or nothing, and the expected answer.
/// The uses that should be listed are in the declaring file: the resolver
/// resolves a later file's use of a type only where the referenced
/// assemblies show no module path could take it, and these projects
/// reference none. So a later file holds a use the resolver leaves alone.
struct Row {
    what: &'static str,
    src: &'static str,
    user: &'static str,
    expected: Expected,
}

const ROWS: &[Row] = &[
    Row {
        what: "plain",
        src: "module Lib\ntype «T»(n: int) =\n    member _.N = n\nlet a : T = new T(3)\n",
        user: "",
        expected: Expected::List,
    },
    Row {
        what: "plain, with a constructor call the resolver leaves alone",
        src: "module Lib\ntype «T»(n: int) =\n    member _.N = n\nlet a : T = new T(3)\nlet b = T 4\n",
        user: "",
        expected: Expected::Refused,
    },
    Row {
        what: "used in backticks",
        src: "module Lib\ntype «T»(n: int) =\n    member _.N = n\nlet a : ``T`` = new ``T``(3)\n",
        user: "",
        expected: Expected::List,
    },
    Row {
        what: "a generic type used with its arity, ``T`1``",
        src: "module Lib\ntype «T»<'a>(x: 'a) =\n    member _.X = x\nlet a : T<int> = new T<int>(3)\nlet b = ``T`1`` 3\n",
        user: "",
        expected: Expected::Refused,
    },
    Row {
        what: "used with arity nought, ``T`0``",
        src: "module Lib\ntype «T»(n: int) =\n    member _.N = n\nlet a : T = new T(3)\nlet b = ``T`0`` 3\n",
        user: "",
        expected: Expected::Refused,
    },
    Row {
        what: "an attribute used by its short form",
        src: "module Lib\ntype «MarkAttribute»() =\n    inherit System.Attribute()\n[<Mark>]\nlet a = 1\n",
        user: "",
        expected: Expected::List,
    },
    Row {
        what: "an attribute used by its short form in a later file, which the resolver leaves alone",
        src: "namespace N\ntype «MarkAttribute»() =\n    inherit System.Attribute()\n",
        user: "namespace N\nmodule User =\n    [<Mark>]\n    let a = 1\n",
        expected: Expected::Refused,
    },
    Row {
        what: "an attribute used by its short form and in full (the resolver records nothing at the full form)",
        src: "module Lib\ntype «MarkAttribute»() =\n    inherit System.Attribute()\n[<Mark>]\nlet a = 1\n[<MarkAttribute>]\nlet b = 2\n",
        user: "",
        expected: Expected::Refused,
    },
    Row {
        what: "an abbreviation of it, never written again",
        src: "module Lib\ntype «T»(n: int) =\n    member _.N = n\ntype Alias = T\nlet a : T = new T(3)\n",
        user: "",
        expected: Expected::Refused,
    },
    Row {
        what: "an abbreviation of it, called as a constructor",
        src: "module Lib\ntype «T»(n: int) =\n    member _.N = n\ntype Alias = T\nlet a : T = new T(3)\nlet b = Alias 1\n",
        user: "",
        expected: Expected::Refused,
    },
    Row {
        what: "an abbreviation of an abbreviation of it, called as a constructor",
        src: "module Lib\ntype «T»(n: int) =\n    member _.N = n\ntype A = T\ntype B = A\nlet b = B 1\n",
        user: "",
        expected: Expected::Refused,
    },
    Row {
        what: "an abbreviation of a generic instance of it, called as a constructor",
        src: "module Lib\ntype «T»<'a>(x: 'a) =\n    member _.X = x\ntype TI = T<int>\nlet a : T<int> = new T<int>(3)\nlet b = TI 1\n",
        user: "",
        expected: Expected::Refused,
    },
    Row {
        what: "an abbreviation of a generic instance of it, never written again",
        src: "module Lib\ntype «T»<'a>(x: 'a) =\n    member _.X = x\ntype TI = T<int>\nlet a : T<int> = new T<int>(3)\n",
        user: "",
        expected: Expected::Refused,
    },
    Row {
        what: "an abbreviation written with a path, called as a constructor",
        src: "module Lib\nmodule Inner =\n    type «T»(n: int) =\n        member _.N = n\ntype P = Inner.T\nlet a : Inner.T = new Inner.T(3)\nlet b = P 1\n",
        user: "",
        expected: Expected::Refused,
    },
    Row {
        what: "named op_, used as its operator",
        src: "module Lib\ntype «op_PlusPlusPlus»(x: int) =\n    member _.X = x\nlet a = (+++) 1\n",
        user: "",
        expected: Expected::Refused,
    },
    Row {
        what: "a keyword in backticks, ``mod``",
        src: "module Lib\ntype «``mod``»(x: int) =\n    member _.X = x\nlet a = ``mod`` 1\nlet b : ``mod`` = a\n",
        user: "",
        expected: Expected::Refused,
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

/// Each row's answer at the type's declaration is a refusal or FCS's list,
/// and refuses exactly where [`ROWS`] says.
#[test]
fn every_spelling_of_a_type_is_listed_as_fcs_reads_it_or_refused() {
    let mut wrong = Vec::new();
    for row in ROWS {
        let dir = tempfile::tempdir().unwrap();
        let open = row.src.find('«').unwrap();
        let close = row.src.find('»').unwrap();
        let lib = row.src.replace(['«', '»'], "");
        let decl = (open, close - '«'.len_utf8());
        let mut sources: Vec<(PathBuf, String)> = vec![(dir.path().join("Lib.fs"), lib)];
        if !row.user.is_empty() {
            sources.push((dir.path().join("User.fs"), row.user.to_string()));
        }
        let items: String = sources
            .iter()
            .map(|(path, _)| format!("    <Compile Include=\"{}\" />\n", path.display()))
            .collect();
        fs::write(
            dir.path().join("Spellings.fsproj"),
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
        // FCS's uses of the type: every record, not its declaration, whose
        // declaration is the type's.
        let lib_path = &sources[0].0;
        let theirs: BTreeSet<(String, usize, usize)> = fcs
            .iter()
            .flat_map(|file| file.uses.iter().map(move |u| (file, u)))
            .filter(|(_, u)| {
                !u.is_from_definition
                    && u.decl.as_ref().is_some_and(|d| {
                        d.file.file_name() == lib_path.file_name() && (d.start, d.end) == decl
                    })
            })
            .map(|(file, u)| {
                (
                    file.path
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    u.start,
                    u.end,
                )
            })
            .collect();
        let text_of = |name: &str| -> &str {
            sources
                .iter()
                .find(|(path, _)| path.file_name().is_some_and(|n| n == name))
                .map(|(_, text)| text.as_str())
                .expect("a project file")
        };
        // `new T<int>(3)` gives a record of `T` and one of `T<int>` at one
        // place: the application's record is its head's.
        let theirs: BTreeSet<(String, usize, usize)> = theirs
            .iter()
            .filter(|(f, s, e)| {
                !theirs.iter().any(|(hf, hs, he)| {
                    hf == f
                        && hs == s
                        && he < e
                        && text_of(f)
                            .get(*he..*e)
                            .is_some_and(|rest| after_blanks_and_comments(rest).starts_with('<'))
                })
            })
            .cloned()
            .collect();

        let mut state = crate::common::state();
        for (path, src) in &sources {
            state
                .docs
                .insert(Uri::from_file_path(path).unwrap(), src.clone());
        }
        let uri = Uri::from_file_path(lib_path).unwrap();
        let answer = references::handle(&mut state, params(&uri, &sources[0].1, decl.0));
        match (answer, row.expected) {
            (Ok(locations), Expected::List) => {
                let ours: BTreeSet<(String, usize, usize)> = locations
                    .iter()
                    .map(|location| {
                        let (name, text) = sources
                            .iter()
                            .find(|(path, _)| Uri::from_file_path(path).unwrap() == location.uri)
                            .map(|(path, text)| {
                                (
                                    path.file_name().unwrap().to_string_lossy().into_owned(),
                                    text,
                                )
                            })
                            .expect("a location in the project");
                        (
                            name,
                            position_to_offset(text, location.range.start),
                            position_to_offset(text, location.range.end),
                        )
                    })
                    .collect();
                // A location matches a use when it covers exactly the use's
                // range, or exactly its last identifier: FCS gives `N.T` the
                // whole path's range.
                let matched: BTreeSet<&(String, usize, usize)> = ours
                    .iter()
                    .filter_map(|(file, start, end)| {
                        theirs.iter().find(|(f, s, e)| {
                            f == file
                                && e == end
                                && start < end
                                && (s == start
                                    || (s < start
                                        && text_of(f)[..*start].ends_with('.')
                                        && !text_of(f)[*start..*end].contains('.')))
                        })
                    })
                    .collect();
                if matched.len() != ours.len() || matched.len() != theirs.len() {
                    wrong.push(format!("{}: listed {ours:?}, FCS has {theirs:?}", row.what));
                }
                if theirs.is_empty() {
                    wrong.push(format!(
                        "{}: FCS reports no use, so the row shows nothing",
                        row.what
                    ));
                }
            }
            (Err(_), Expected::Refused) => {}
            (answer, expected) => {
                wrong.push(format!(
                    "{}: expected {expected:?}, answered {answer:?} (FCS has {theirs:?})",
                    row.what
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
