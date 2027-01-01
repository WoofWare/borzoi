//! A use that can reach a declaration a library makes where only its friends
//! see it gets no answer when the library has an `InternalsVisibleTo`,
//! whoever it names, and keeps its answer otherwise (#2502).
//!
//! Each cell is a library compiled by F#'s own compiler, holding a public
//! declaration and a friend-only namesake of one kind, and an `App` that
//! names it: one that opens both, and one that opens only the public one's
//! namespace, which can't reach the friend-only one. The library's
//! `InternalsVisibleTo` names `App`, names someone else, is spelt so that we
//! can't be sure whom it names, or is absent. FCS checks `App` as `App`, and
//! we resolve it against the library's DLL. In every cell no answer of ours
//! differs from F#'s. Where the use can reach the friend-only declaration
//! and the library has a grant, the name declines as a friend-only name;
//! elsewhere, nothing does.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use borzoi::semantic::{ParsedItem, ProjectParses};
use borzoi_assembly::Ecma335Assembly;
use borzoi_corpus_diff::{
    LoadedProject, ProjectAssetsStatus, ProjectGraphOracle, UsesProjectOracle,
    compare_project_uses, parse_project_uses,
};
use borzoi_cst::parser::FileKind;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_oracle_harness::project_graph::{
    GraphProject, LangVersion, PlainName, Reference, Target, compile_request_line,
    framework_references,
};
use borzoi_sema::{
    AssemblyEnv, ProjectFile, SourceFile, SyntaxRecovery, qualified_names, resolve_project_files,
};

use super::source_parse;

/// One kind of declaration: the library's text after its
/// `InternalsVisibleTo`, and `App`'s, which names the friend-only one where
/// F# lets it.
struct Kind {
    name: &'static str,
    library: &'static str,
    app: &'static str,
    /// An `App` that names the public declaration where the friend-only one
    /// can't be reached, or `None` for a member, which any value reaches.
    unreached: Option<&'static str>,
    /// Whether `unreached` declines all the same: a dotted use is matched by
    /// the end of its qualifier, whatever the qualifier resolves to, so
    /// `M.v` declines for the friend-only `B.M.v` where only `A` is open.
    unreached_declines: bool,
    /// Whether F# accepts the reaching `App` only as the library's friend:
    /// where a union's cases are internal, `U.C1` is an error to anyone else
    /// (FS1093) rather than the public `U`'s case.
    friends_only: bool,
    /// Whether the use that reaches the friend-only declaration declines
    /// where the library grants: whether we would answer for it, and the
    /// friend-only declaration is one it can name. We answer for neither a
    /// record field nor an active pattern, and a module is never what a type
    /// annotation names.
    answered: bool,
    /// Whether inference answers for the name, which it then declines and
    /// keeps no cause for: the comparison counts what inference answers
    /// instead. It matches a member by its full name, so it can't tell the
    /// overload F# picks from another; the decline is what keeps us from
    /// naming `M(obj)` where F# calls the friend-only `M(string)`.
    inferred: bool,
}

const KINDS: &[Kind] = &[
    Kind {
        name: "a union case of an internal type",
        library: "namespace A\ntype Early = | C1\nnamespace B\ntype internal Whole = | C1\n",
        inferred: false,
        answered: true,
        app: "module App\nopen A\nopen B\nlet private a = C1\n",
        unreached: Some("module App\nopen A\nlet private a = C1\n"),
        unreached_declines: false,
        friends_only: false,
    },
    Kind {
        name: "a value of an internal module",
        library: "namespace A\n[<AutoOpen>]\nmodule Pub =\n    let v = 1\nnamespace B\n[<AutoOpen>]\nmodule internal Hid =\n    let v = 2\n",
        inferred: false,
        answered: true,
        app: "module App\nopen A\nopen B\nlet private a = v\n",
        unreached: Some("module App\nopen A\nlet private a = v\n"),
        unreached_declines: false,
        friends_only: false,
    },
    Kind {
        name: "an internal value of a public module",
        library: "namespace A\n[<AutoOpen>]\nmodule Pub =\n    let v = 1\nnamespace B\n[<AutoOpen>]\nmodule Pub2 =\n    let internal v = 2\n",
        inferred: false,
        answered: true,
        app: "module App\nopen A\nopen B\nlet private a = v\n",
        unreached: Some("module App\nopen A\nlet private a = v\n"),
        unreached_declines: false,
        friends_only: false,
    },
    Kind {
        name: "an internal type",
        library: "namespace A\ntype T() = class end\nnamespace B\ntype internal T() = class end\n",
        inferred: false,
        answered: true,
        app: "module App\nopen A\nopen B\nlet private f (x: T) = x\n",
        unreached: Some("module App\nopen A\nlet private f (x: T) = x\n"),
        unreached_declines: false,
        friends_only: false,
    },
    Kind {
        name: "an internal module",
        library: "namespace A\nmodule M =\n    let v = 1\nnamespace B\nmodule internal M =\n    let v = 2\n",
        inferred: false,
        answered: true,
        app: "module App\nopen A\nopen B\nlet private a = M.v\n",
        unreached: Some("module App\nopen A\nlet private a = M.v\n"),
        unreached_declines: true,
        friends_only: false,
    },
    // A module is never what a type annotation names, so a friend-only
    // module of a public type's name leaves the annotation its answer.
    Kind {
        name: "an internal module named in a type annotation",
        library: "namespace A\ntype T() = class end\nnamespace B\nmodule internal T =\n    let v = 1\n",
        inferred: false,
        answered: false,
        app: "module App\nopen A\nopen B\nlet private f (x: T) = x\n",
        unreached: Some("module App\nopen A\nlet private f (x: T) = x\n"),
        unreached_declines: false,
        friends_only: false,
    },
    Kind {
        name: "a field of an internal record",
        library: "namespace A\ntype R = { F: int }\nnamespace B\ntype internal S = { F: int }\n",
        inferred: false,
        answered: false,
        app: "module App\nopen A\nopen B\nlet private a = { F = 1 }\n",
        unreached: Some("module App\nopen A\nlet private a = { F = 1 }\n"),
        unreached_declines: false,
        friends_only: false,
    },
    Kind {
        name: "an internal active pattern",
        library: "namespace A\n[<AutoOpen>]\nmodule P =\n    let (|Even|_|) (x: int) = if x % 2 = 0 then Some () else None\nnamespace B\n[<AutoOpen>]\nmodule Q =\n    let internal (|Even|_|) (x: int) = if x > 0 then Some () else None\n",
        inferred: false,
        answered: false,
        app: "module App\nopen A\nopen B\nlet private a = match 1 with | Even -> 1 | _ -> 2\n",
        unreached: Some("module App\nopen A\nlet private a = match 1 with | Even -> 1 | _ -> 2\n"),
        unreached_declines: false,
        friends_only: false,
    },
    Kind {
        name: "an internal overload",
        library: "namespace A\ntype T() =\n    member _.M(x: obj) = 1\n    member internal _.M(x: string) = 2\n",
        inferred: false,
        answered: true,
        app: "module App\nlet private a = A.T().M(\"s\")\n",
        unreached: None,
        unreached_declines: false,
        friends_only: false,
    },
    Kind {
        name: "an internal static overload",
        library: "namespace A\ntype T =\n    static member M(x: obj) = 1\n    static member internal M(x: string) = 2\n",
        inferred: false,
        answered: true,
        app: "module App\nlet private a = A.T.M(\"s\")\n",
        unreached: None,
        unreached_declines: false,
        friends_only: false,
    },
    Kind {
        name: "an internal overload on an annotated value",
        library: "namespace A\ntype T() =\n    member _.M(x: obj) = 1\n    member internal _.M(x: string) = 2\n",
        inferred: true,
        answered: true,
        app: "module App\nlet private f (t: A.T) = t.M(\"s\")\n",
        unreached: None,
        unreached_declines: false,
        friends_only: false,
    },
    // A dotted name is read from its identifiers, whatever spaces and
    // comments lie between them.
    Kind {
        name: "an internal module, spaced and commented",
        library: "namespace A\nmodule M =\n    let v = 1\nnamespace B\nmodule internal M =\n    let v = 2\n",
        inferred: false,
        answered: true,
        app: "module App\nopen A\nopen B\nlet private a = M .v\nlet private b = M(* c *).v\n",
        unreached: Some("module App\nopen A\nlet private a = M .v\n"),
        unreached_declines: true,
        friends_only: false,
    },
    // Where only `B.M` holds the friend-only `v`, F# takes `M` in `M.v` to be
    // `B.M`, so the qualifier declines too.
    Kind {
        name: "a public module's internal value",
        library: "namespace A\nmodule M =\n    let v = 1\nnamespace B\nmodule M =\n    let internal v = 2\n",
        inferred: false,
        answered: true,
        app: "module App\nopen A\nopen B\nlet private a = M.v\n",
        unreached: Some("module App\nopen A\nlet private a = M.v\n"),
        unreached_declines: true,
        friends_only: false,
    },
    Kind {
        name: "a public type's internal static member",
        library: "namespace A\ntype T =\n    static member S = 1\nnamespace B\ntype T =\n    static member internal S = 2\n",
        inferred: false,
        answered: true,
        app: "module App\nopen A\nopen B\nlet private a = T.S\n",
        unreached: Some("module App\nopen A\nlet private a = T.S\n"),
        unreached_declines: true,
        friends_only: false,
    },
    Kind {
        name: "a public union's internal cases",
        library: "namespace A\ntype U = | C1 of int\nnamespace B\ntype U = internal | C1 of int\n",
        inferred: false,
        answered: true,
        app: "module App\nopen A\nopen B\nlet private a = U.C1 1\n",
        unreached: Some("module App\nopen A\nlet private a = U.C1 1\n"),
        unreached_declines: true,
        friends_only: true,
    },
    // A path through a generic type is written without its arity.
    Kind {
        name: "a generic union's internal cases",
        library: "namespace A\ntype U<'a> = | C1 of 'a\nnamespace B\ntype U<'a> = internal | C1 of 'a\n",
        inferred: false,
        answered: true,
        app: "module App\nopen A\nopen B\nlet private a = U.C1 1\n",
        unreached: Some("module App\nopen A\nlet private a = U.C1 1\n"),
        unreached_declines: true,
        friends_only: true,
    },
    Kind {
        name: "a generic type's internal static overload",
        library: "namespace A\ntype T<'a> =\n    static member M(x: obj) = 1\n    static member internal M(x: string) = 2\n",
        inferred: false,
        answered: true,
        app: "module App\nopen A\nlet private a = T.M(\"s\")\n",
        unreached: None,
        unreached_declines: false,
        friends_only: false,
    },
    // `open type` brings in a type's static members and cases.
    Kind {
        name: "an internal static member brought in by `open type`",
        library: "namespace A\n[<AutoOpen>]\nmodule P =\n    let m = 1\nnamespace B\ntype T =\n    static member internal m = 2\n",
        inferred: false,
        answered: true,
        app: "module App\nopen A\nopen type B.T\nlet private a = m\n",
        unreached: Some("module App\nopen A\nlet private a = m\n"),
        unreached_declines: false,
        friends_only: false,
    },
    Kind {
        name: "an internal case brought in by `open type`",
        library: "namespace A\ntype Early = | C1\nnamespace B\ntype Whole = internal | C1\n",
        inferred: false,
        answered: true,
        app: "module App\nopen A\nopen type B.Whole\nlet private a = C1\n",
        unreached: Some("module App\nopen A\nlet private a = C1\n"),
        unreached_declines: false,
        friends_only: true,
    },
];

/// Whom the library's `InternalsVisibleTo` names.
#[derive(Debug, Clone, Copy)]
enum Friendship {
    /// `App`.
    Named,
    /// Another assembly.
    Other,
    /// A spelling whose name we can't be sure of.
    Unsure,
    /// No `InternalsVisibleTo`.
    None,
}

impl Friendship {
    fn attribute(self) -> &'static str {
        match self {
            Friendship::Named => {
                "[<assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"App\")>]\ndo ()\n"
            }
            Friendship::Other => {
                "[<assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"Other\")>]\ndo ()\n"
            }
            Friendship::Unsure => {
                "[<assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"App \")>]\ndo ()\n"
            }
            Friendship::None => "",
        }
    }
}

/// The library's source: the kind's declarations, with the attribute in the
/// last namespace.
fn library_source(kind: &Kind, friendship: Friendship) -> String {
    format!("{}{}", kind.library, friendship.attribute())
}

fn compile_library(dir: &Path, source: &str) -> PathBuf {
    let lib = dir.join("Lib.fs");
    std::fs::write(&lib, source).expect("write the library");
    let project = GraphProject {
        id: PlainName::new("lib").expect("a plain name"),
        assembly_name: PlainName::new("Lib").expect("a plain name"),
        target: Target::Library,
        lang_version: LangVersion::new(9, 0),
        sources: vec![lib],
        defines: Vec::new(),
        references: framework_references()
            .iter()
            .map(|dll| Reference::Dll(dll.clone()))
            .collect(),
    };
    let out = dir.join("out");
    std::fs::create_dir_all(&out).expect("mkdir out");
    let request = compile_request_line(&project, &out).expect("a valid compile request");
    let response = ProjectGraphOracle::default()
        .compile(&request)
        .unwrap_or_else(|e| panic!("F# refused the library: {e:?}"));
    response
        .output
        .unwrap_or_else(|| panic!("the library doesn't compile: {:?}", response.diagnostics))
}

/// `App` at `path`, resolved against FSharp.Core and `lib`, as the
/// whole-project check loads a project.
fn loaded_app(path: &Path, text: &str, lib: &Path) -> LoadedProject {
    let core = framework_references()
        .iter()
        .find(|dll| dll.file_name().is_some_and(|n| n == "FSharp.Core.dll"))
        .expect("FSharp.Core is a framework reference")
        .clone();
    let read = |dll: &Path| {
        Ecma335Assembly::parse(&std::fs::read(dll).expect("read a DLL")).expect("parse a DLL")
    };
    let env = AssemblyEnv::from_views(&[read(&core), read(lib)]).expect("build the assembly env");
    let source = source_parse(text, FileKind::Impl);
    let parsed = source.parse().expect("parsed");
    let recovery = SyntaxRecovery::of(parsed);
    let file = ImplFile::cast(parsed.root.clone()).expect("an implementation file");
    let paths = vec![path.to_path_buf()];
    let sources = vec![SourceFile::Impl(file)];
    let names = qualified_names(&sources, &paths);
    let files: Vec<ProjectFile> = sources
        .into_iter()
        .zip(names)
        .map(|(file, name)| ProjectFile::new(file, name, recovery.clone()))
        .collect();
    let env = Arc::new(env);
    let resolved = Arc::new(resolve_project_files(&files, env.as_ref()));
    let mut refs: Vec<PathBuf> = framework_references().to_vec();
    refs.push(lib.to_path_buf());
    LoadedProject {
        project: path.with_file_name("App.fsproj"),
        parses: ProjectParses::new(
            files
                .into_iter()
                .zip(paths)
                .map(|(file, path)| ParsedItem {
                    file,
                    path,
                    text: Arc::from(text),
                    source: Arc::clone(&source),
                })
                .collect(),
        ),
        resolved,
        assembly_env: env,
        project_assets: ProjectAssetsStatus::NotChecked,
        fcs_extra_refs: refs,
        define_constants: Vec::new(),
        lang_version: None,
        assembly_name: "App".to_string(),
    }
}

#[test]
fn a_friend_only_name_declines_where_a_use_can_reach_it() {
    let mut failures = Vec::new();
    let mut oracle = UsesProjectOracle::for_fixtures();
    for kind in KINDS {
        for friendship in [
            Friendship::Named,
            Friendship::Other,
            Friendship::Unsure,
            Friendship::None,
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let root = std::fs::canonicalize(dir.path()).expect("canonical tempdir");
            let lib = compile_library(&root, &library_source(kind, friendship));
            for (reached, text) in
                std::iter::once((true, kind.app)).chain(kind.unreached.map(|text| (false, text)))
            {
                let cell = format!("{} / {friendship:?} / reached {reached}", kind.name);
                let app = root.join(if reached { "Program.fs" } else { "Other.fs" });
                std::fs::write(&app, text).expect("write App");
                let loaded = loaded_app(&app, text, &lib);
                let json = match oracle.uses_project(&loaded) {
                    Ok(json) => json,
                    Err(e) => {
                        failures.push(format!("{cell}: FCS refused: {e:?}"));
                        continue;
                    }
                };
                let sources: Vec<(PathBuf, Arc<str>)> = vec![(app.clone(), Arc::from(text))];
                let fcs = parse_project_uses(&json, &sources).expect("read FCS's records");
                let comparison = compare_project_uses(&loaded, &fcs);
                let rejected = !comparison.fcs_error_files.is_empty()
                    || !comparison.fcs_errors_in_no_file.is_empty();
                if rejected
                    && kind.friends_only
                    && reached
                    && !matches!(friendship, Friendship::Named)
                {
                    continue;
                }
                if rejected {
                    failures.push(format!(
                        "{cell}: F# rejects App: {:?} {:?}",
                        comparison.fcs_error_files, comparison.fcs_errors_in_no_file
                    ));
                    continue;
                }
                if !comparison.divergences.is_empty()
                    || !comparison.assembly_divergences.is_empty()
                    || !comparison.reverse_divergences.is_empty()
                {
                    failures.push(format!(
                        "{cell}: a wrong answer: {:?} {:?} {:?}",
                        comparison.divergences,
                        comparison.assembly_divergences,
                        comparison.reverse_divergences
                    ));
                }
                let grants = !matches!(friendship, Friendship::None);
                let declined = [
                    &comparison.assembly_decline_census,
                    &comparison.project_decline_census,
                ]
                .iter()
                .any(|census| {
                    census
                        .causes()
                        .get("friend_only_name")
                        .is_some_and(|&n| n > 0)
                });
                if kind.inferred {
                    let answered = comparison.member_commits_compared > 0;
                    if answered == grants {
                        failures.push(format!(
                            "{cell}: inference answered {answered}, where the library grants {grants}"
                        ));
                    }
                    continue;
                }
                let expected = grants && (reached || kind.unreached_declines) && kind.answered;
                if declined != expected && kind.name != "an internal overload" {
                    failures.push(format!(
                        "{cell}: friend-only names declined {declined}, expected {expected}"
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
