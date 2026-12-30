//! Tests for the `workspace/symbol` handler.
//!
//! Drive `handle` directly with a populated `State` (the JSON-RPC round-trip
//! lives in `lsp_integration.rs`). These pin the algorithm: the search set is
//! the owning projects of the open source buffers; symbols are the same
//! top-level exports `textDocument/documentSymbol` surfaces, filtered by a
//! case-insensitive substring `query`.

use borzoi::uri::UriExt as _;
use std::fs;
use std::path::Path;

use borzoi::handlers::workspace_symbol;
use borzoi::server::State;
use lsp_types::{
    PartialResultParams, SymbolInformation, SymbolKind, Uri, WorkDoneProgressParams,
    WorkspaceSymbolParams, WorkspaceSymbolResponse,
};
use tempfile::TempDir;

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn params(query: &str) -> WorkspaceSymbolParams {
    WorkspaceSymbolParams {
        query: query.to_string(),
        partial_result_params: PartialResultParams::default(),
        work_done_progress_params: WorkDoneProgressParams::default(),
    }
}

/// Run the handler and unwrap the `Flat` response shape it always returns.
fn run(state: &mut State, query: &str) -> Vec<SymbolInformation> {
    match workspace_symbol::handle(state, params(query)) {
        Some(WorkspaceSymbolResponse::Flat(symbols)) => symbols,
        Some(WorkspaceSymbolResponse::Nested(_)) => panic!("expected the Flat response shape"),
        None => panic!("handler must always return Some, never an error envelope"),
    }
}

fn names(symbols: &[SymbolInformation]) -> Vec<&str> {
    let mut out: Vec<&str> = symbols.iter().map(|s| s.name.as_str()).collect();
    out.sort_unstable();
    out
}

/// A two-file project with both files open in the editor.
fn two_file_project() -> (TempDir, State, Uri, Uri) {
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("P.fsproj");
    let a = tmp.path().join("A.fs");
    let b = tmp.path().join("B.fs");
    write(
        &proj,
        r#"<Project>
          <ItemGroup>
            <Compile Include="A.fs" />
            <Compile Include="B.fs" />
          </ItemGroup>
        </Project>"#,
    );
    let a_src = "module Shared\nlet foo = 1\n";
    let b_src = "module Other\nlet bar = 2\n";
    write(&a, a_src);
    write(&b, b_src);

    let a_uri = Uri::from_file_path(&a).unwrap();
    let b_uri = Uri::from_file_path(&b).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(a_uri.clone(), a_src.to_string());
    state.docs.insert(b_uri.clone(), b_src.to_string());
    (tmp, state, a_uri, b_uri)
}

#[test]
fn finds_top_level_symbols_across_the_project() {
    let (_tmp, mut state, a_uri, b_uri) = two_file_project();
    // An empty query matches everything.
    let symbols = run(&mut state, "");
    assert_eq!(names(&symbols), vec!["bar", "foo"], "{symbols:#?}");

    // Each symbol is reported against its own file.
    let foo = symbols.iter().find(|s| s.name == "foo").unwrap();
    let bar = symbols.iter().find(|s| s.name == "bar").unwrap();
    assert_eq!(foo.location.uri, a_uri);
    assert_eq!(bar.location.uri, b_uri);
    // The `foo` binder sits at line 1, columns 4..7.
    assert_eq!(foo.location.range.start.line, 1);
    assert_eq!(foo.location.range.start.character, 4);
}

#[test]
fn query_filters_case_insensitively() {
    let (_tmp, mut state, _a, _b) = two_file_project();
    // `FO` matches `foo` regardless of case; `bar` is excluded.
    let symbols = run(&mut state, "FO");
    assert_eq!(names(&symbols), vec!["foo"], "{symbols:#?}");
}

#[test]
fn searches_the_whole_project_when_only_one_file_is_open() {
    // The headline value: opening *one* file makes the entire project's
    // top-level symbols searchable — `B.fs`'s `bar` is found even though only
    // `A.fs` is open, because both are in the project's Compile list.
    let (_tmp, mut state, a_uri, b_uri) = two_file_project();
    // Close B's buffer (only A.fs open).
    state.docs.remove(&b_uri);

    let symbols = run(&mut state, "bar");
    assert_eq!(names(&symbols), vec!["bar"], "{symbols:#?}");
    // `bar` is reported against B.fs's on-disk URI even though B isn't open.
    assert_eq!(symbols[0].location.uri, b_uri);
    // Sanity: A.fs is the open buffer driving project discovery.
    assert!(state.docs.keys().any(|uri| *uri == a_uri));
}

#[test]
fn distinguishes_function_and_value_kinds() {
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("P.fsproj");
    let a = tmp.path().join("A.fs");
    write(
        &proj,
        r#"<Project><ItemGroup><Compile Include="A.fs" /></ItemGroup></Project>"#,
    );
    let src = "let value = 1\nlet func x = x\n";
    write(&a, src);

    let a_uri = Uri::from_file_path(&a).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(a_uri.clone(), src.to_string());

    let symbols = run(&mut state, "");
    let value = symbols.iter().find(|s| s.name == "value").unwrap();
    let func = symbols.iter().find(|s| s.name == "func").unwrap();
    assert_eq!(value.kind, SymbolKind::VARIABLE);
    assert_eq!(func.kind, SymbolKind::FUNCTION);
}

#[test]
fn parameters_are_not_workspace_symbols() {
    // `let func x = x` binds a parameter `x`, but only top-level exports are
    // surfaced, so an empty query returns `func` and never the parameter.
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("P.fsproj");
    let a = tmp.path().join("A.fs");
    write(
        &proj,
        r#"<Project><ItemGroup><Compile Include="A.fs" /></ItemGroup></Project>"#,
    );
    let src = "let func x = x\n";
    write(&a, src);
    let a_uri = Uri::from_file_path(&a).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(a_uri, src.to_string());

    let all = run(&mut state, "");
    assert_eq!(names(&all), vec!["func"], "{all:#?}");
}

#[test]
fn orphan_buffer_falls_back_to_single_file_extraction() {
    // A `.fs` file under no `.fsproj` still has its own top-level symbols
    // searchable, via the single-file fallback (mirrors the references
    // handler's degradation discipline).
    let tmp = TempDir::new().unwrap();
    let loose = tmp.path().join("Loose.fs");
    let src = "let orphanSym = 1\n";
    write(&loose, src);
    let uri = Uri::from_file_path(&loose).unwrap();

    let mut state = crate::common::state().with_ownership_ceiling(tmp.path());
    state.docs.insert(uri.clone(), src.to_string());

    let symbols = run(&mut state, "orphan");
    assert_eq!(names(&symbols), vec!["orphanSym"], "{symbols:#?}");
    assert_eq!(symbols[0].location.uri, uri);
}

/// Two open files of the *same* project, reached via path-equal but
/// byte-distinct directory spellings (here a casing flip on a
/// case-insensitive filesystem), must fold the project once — not twice.
/// `owning_project` returns the project path spelled however the opening file
/// was, so a raw `PathBuf` dedup would let both spellings through and emit
/// every symbol twice. Gated to case-insensitive platforms because on a
/// case-sensitive one the two spellings are genuinely different paths.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn same_project_via_different_path_spellings_is_not_duplicated() {
    let tmp = TempDir::new().unwrap();
    let proj_dir = tmp.path().join("proj");
    let proj = proj_dir.join("P.fsproj");
    let a = proj_dir.join("A.fs");
    let b = proj_dir.join("B.fs");
    write(
        &proj,
        r#"<Project>
          <ItemGroup>
            <Compile Include="A.fs" />
            <Compile Include="B.fs" />
          </ItemGroup>
        </Project>"#,
    );
    write(&a, "let aSym = 1\n");
    write(&b, "let bSym = 2\n");

    // Open A under the real (lowercase) dir and B under an upper-cased dir that
    // resolves to the same directory on a case-insensitive filesystem.
    let a_uri = Uri::from_file_path(&a).unwrap();
    let b_uri = Uri::from_file_path(tmp.path().join("PROJ").join("B.fs")).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(a_uri, "let aSym = 1\n".to_string());
    state.docs.insert(b_uri, "let bSym = 2\n".to_string());

    let symbols = run(&mut state, "");
    assert_eq!(
        names(&symbols),
        vec!["aSym", "bSym"],
        "each symbol must appear exactly once: {symbols:#?}"
    );
}

#[test]
fn shared_file_compiled_by_two_open_projects_is_listed_once() {
    // The link case: one `Shared.fs` is `<Compile>`d by both `A` and `B`. With
    // a file from each project open, both projects are folded — but the shared
    // file's symbols must appear once, not once per including project.
    let tmp = TempDir::new().unwrap();
    let shared = tmp.path().join("Shared.fs");
    let a_proj = tmp.path().join("A").join("A.fsproj");
    let b_proj = tmp.path().join("B").join("B.fsproj");
    let a_own = tmp.path().join("A").join("AOwn.fs");
    let b_own = tmp.path().join("B").join("BOwn.fs");
    write(
        &a_proj,
        r#"<Project>
          <ItemGroup>
            <Compile Include="AOwn.fs" />
            <Compile Include="../Shared.fs" />
          </ItemGroup>
        </Project>"#,
    );
    write(
        &b_proj,
        r#"<Project>
          <ItemGroup>
            <Compile Include="BOwn.fs" />
            <Compile Include="../Shared.fs" />
          </ItemGroup>
        </Project>"#,
    );
    write(&shared, "let sharedSym = 1\n");
    write(&a_own, "let aOwnSym = 1\n");
    write(&b_own, "let bOwnSym = 1\n");

    // Open one file from each project so both projects enter the search set.
    let a_uri = Uri::from_file_path(&a_own).unwrap();
    let b_uri = Uri::from_file_path(&b_own).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(a_uri, "let aOwnSym = 1\n".to_string());
    state.docs.insert(b_uri, "let bOwnSym = 1\n".to_string());

    let symbols = run(&mut state, "");
    assert_eq!(
        names(&symbols),
        vec!["aOwnSym", "bOwnSym", "sharedSym"],
        "the shared file's symbol must appear exactly once: {symbols:#?}"
    );
}

#[test]
fn shared_file_exposes_each_projects_active_if_branch() {
    // A linked file with an `#if`, compiled by two projects with *different*
    // `DefineConstants`, exposes a *different* symbol to each. Dedup must be by
    // symbol identity, not by path: collapsing the file after the first project
    // would drop the other project's branch symbol. Both must appear.
    let tmp = TempDir::new().unwrap();
    let shared = tmp.path().join("Shared.fs");
    let a_proj = tmp.path().join("A").join("A.fsproj");
    let b_proj = tmp.path().join("B").join("B.fsproj");
    let a_own = tmp.path().join("A").join("AOwn.fs");
    let b_own = tmp.path().join("B").join("BOwn.fs");
    // A defines FOO (so Shared.fs exposes `fooOnly`); B does not (so it exposes
    // `elseOnly`).
    write(
        &a_proj,
        r#"<Project>
          <PropertyGroup><DefineConstants>FOO</DefineConstants></PropertyGroup>
          <ItemGroup>
            <Compile Include="AOwn.fs" />
            <Compile Include="../Shared.fs" />
          </ItemGroup>
        </Project>"#,
    );
    write(
        &b_proj,
        r#"<Project>
          <ItemGroup>
            <Compile Include="BOwn.fs" />
            <Compile Include="../Shared.fs" />
          </ItemGroup>
        </Project>"#,
    );
    write(
        &shared,
        "#if FOO\nlet fooOnly = 1\n#else\nlet elseOnly = 1\n#endif\n",
    );
    write(&a_own, "let aOwnSym = 1\n");
    write(&b_own, "let bOwnSym = 1\n");

    let a_uri = Uri::from_file_path(&a_own).unwrap();
    let b_uri = Uri::from_file_path(&b_own).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(a_uri, "let aOwnSym = 1\n".to_string());
    state.docs.insert(b_uri, "let bOwnSym = 1\n".to_string());

    let symbols = run(&mut state, "");
    assert_eq!(
        names(&symbols),
        vec!["aOwnSym", "bOwnSym", "elseOnly", "fooOnly"],
        "each project's active #if branch symbol must survive: {symbols:#?}"
    );
}

#[test]
fn query_matches_non_ascii_identifiers_case_insensitively() {
    // F# identifiers can be Unicode; the advertised case-insensitive match must
    // fold non-ASCII letters too (`CAFÉ` should find `café`).
    let tmp = TempDir::new().unwrap();
    let loose = tmp.path().join("Loose.fs");
    let src = "let café = 1\n";
    write(&loose, src);
    let uri = Uri::from_file_path(&loose).unwrap();

    let mut state = crate::common::state().with_ownership_ceiling(tmp.path());
    state.docs.insert(uri, src.to_string());

    let symbols = run(&mut state, "CAFÉ");
    assert_eq!(names(&symbols), vec!["café"], "{symbols:#?}");
}

#[test]
fn open_linked_file_is_not_reparsed_under_wrong_defines() {
    // A shared file lives outside any project tree and is linked into a project
    // that defines FOO. When the shared file is *open*, the project fold already
    // emits its symbols under the correct (FOO) defines. The single-file
    // fallback must not *also* reparse it under its own (orphan → default)
    // symbol set, which would activate the `#else` branch and surface `notFoo`
    // — a symbol no searched project compiles.
    let tmp = TempDir::new().unwrap();
    let shared = tmp.path().join("shared").join("Lib.fs");
    let app_proj = tmp.path().join("app").join("App.fsproj");
    let app_own = tmp.path().join("app").join("App.fs");
    write(
        &app_proj,
        r#"<Project>
          <PropertyGroup><DefineConstants>FOO</DefineConstants></PropertyGroup>
          <ItemGroup>
            <Compile Include="App.fs" />
            <Compile Include="../shared/Lib.fs" />
          </ItemGroup>
        </Project>"#,
    );
    write(&app_own, "let appSym = 1\n");
    let lib_src = "#if FOO\nlet onlyFoo = 1\n#else\nlet notFoo = 1\n#endif\n";
    write(&shared, lib_src);

    // Open App.fs (folds the App project) and the shared Lib.fs itself.
    let app_uri = Uri::from_file_path(&app_own).unwrap();
    let lib_uri = Uri::from_file_path(&shared).unwrap();
    let mut state = crate::common::state().with_ownership_ceiling(tmp.path());
    state.docs.insert(app_uri, "let appSym = 1\n".to_string());
    state.docs.insert(lib_uri, lib_src.to_string());

    let symbols = run(&mut state, "");
    assert_eq!(
        names(&symbols),
        vec!["appSym", "onlyFoo"],
        "the fallback must not surface the wrong-branch `notFoo`: {symbols:#?}"
    );
}

/// Create the given projects and a file `shared/Lib.fs`. Open one file beside each
/// project as well as `Lib.fs`, and return the symbols found in `Lib.fs`.
///
/// `projects` gives each project's path and the XML inside its `<Project>` element.
/// Every project also lists a file that doesn't exist, so borzoi can't analyse any of
/// them as a whole and searches each open file separately.
fn symbols_in_linked_file(projects: &[(&str, &str)], lib_src: &str) -> Vec<String> {
    let tmp = TempDir::new().unwrap();
    let mut state = crate::common::state().with_ownership_ceiling(tmp.path());
    for (path, xml) in projects {
        let project = tmp.path().join(path);
        write(
            &project,
            &format!(
                r#"<Project>{xml}<ItemGroup><Compile Include="Missing.fs" /></ItemGroup></Project>"#
            ),
        );
        assert_eq!(
            state.workspace.project(&project).unwrap().items_uncertain,
            xml.contains("<Compile") && xml.contains("Condition=\"$("),
            "do we know which files {path} compiles?"
        );
        let own = project.with_extension("fs");
        write(&own, "let own = 1\n");
        state
            .docs
            .insert(Uri::from_file_path(&own).unwrap(), "let own = 1\n".into());
    }
    let lib = tmp.path().join("shared").join("Lib.fs");
    write(&lib, lib_src);
    let lib_uri = Uri::from_file_path(&lib).unwrap();
    state.docs.insert(lib_uri.clone(), lib_src.to_string());

    let mut found: Vec<String> = run(&mut state, "")
        .into_iter()
        .filter(|symbol| symbol.location.uri == lib_uri)
        .map(|symbol| symbol.name)
        .collect();
    found.sort_unstable();
    found
}

/// If borzoi can't analyse a project as a whole, an open file that the project links
/// from another directory must still be read with that project's `DefineConstants`.
/// Reading it as a standalone file would list a symbol from the wrong `#if` branch.
#[test]
fn open_linked_file_of_an_unanalysable_project_uses_that_projects_defines() {
    /// Each project's path and the XML inside its `<Project>` element.
    type Projects = Vec<(String, String)>;

    const LINK: &str = r#"<ItemGroup><Compile Include="../shared/Lib.fs" /></ItemGroup>"#;
    const FOO: &str = "<PropertyGroup><DefineConstants>FOO</DefineConstants></PropertyGroup>";
    // We can't evaluate this condition, so we don't know whether `FOO` is defined.
    const MAYBE_FOO: &str = r#"<PropertyGroup><Unread>$([System.String]::Copy('x'))</Unread><DefineConstants Condition="'$(Unread)' == 'x'">FOO</DefineConstants></PropertyGroup>"#;
    // Likewise, we don't know whether the project compiles the file.
    const MAYBE_REMOVED: &str = r#"<ItemGroup><Compile Remove="../shared/Lib.fs" Condition="$([System.String]::Copy('x')) == 'x'" /></ItemGroup>"#;

    let foo_link = format!("{FOO}{LINK}");
    let maybe_foo_link = format!("{MAYBE_FOO}{LINK}");
    let maybe_removed = format!("{FOO}{LINK}{MAYBE_REMOVED}");
    let maybe_added = format!(
        r#"{FOO}<ItemGroup><Compile Include="../shared/Lib.fs" Condition="$([System.String]::Copy('x')) == 'x'" /></ItemGroup>"#
    );
    let app = |xml: &str| vec![("app/App.fsproj".to_string(), xml.to_string())];
    let with = |mut projects: Projects, path: &str, xml: &str| {
        projects.push((path.to_string(), xml.to_string()));
        projects
    };

    // For each case: the projects, then the symbols expected from a file that reads
    // `FOO`. A file with no `#if` must always give its symbol, and so must a file that
    // reads only `COMPILED`, which is always defined in an `.fs` file.
    let cases: Vec<(&str, Projects, &[&str])> = vec![
        ("defines FOO", app(&foo_link), &["always", "withFoo"]),
        ("doesn't define FOO", app(LINK), &["always", "withoutFoo"]),
        ("may define FOO", app(&maybe_foo_link), &[]),
        ("lists the file but may remove it", app(&maybe_removed), &[]),
        ("may add the file", app(&maybe_added), &[]),
        (
            "one project links to the file and another may link to it",
            with(app(&foo_link), "other/Other.fsproj", &maybe_added),
            &["always", "withFoo"],
        ),
        (
            "a project beside the file doesn't compile it and another may link to it",
            with(app(&maybe_added), "shared/Shared.fsproj", ""),
            &[],
        ),
        ("doesn't link the file", app(FOO), &["always", "withoutFoo"]),
        (
            "two projects that disagree about FOO",
            with(app(&foo_link), "other/Other.fsproj", LINK),
            // Use the first project.
            &["always", "withFoo"],
        ),
        (
            "one project defines FOO and another may define it",
            with(app(&foo_link), "other/Other.fsproj", &maybe_foo_link),
            &["always", "withFoo"],
        ),
        (
            "the file is also compiled by a project beside it",
            with(
                app(&foo_link),
                "shared/Shared.fsproj",
                r#"<ItemGroup><Compile Include="Lib.fs" /></ItemGroup>"#,
            ),
            &["always", "withoutFoo"],
        ),
    ];
    let reads_foo = "let always = 1\n#if FOO\nlet withFoo = 1\n#else\nlet withoutFoo = 1\n#endif\n";
    for (case, projects, expected) in &cases {
        let projects: Vec<(&str, &str)> = projects
            .iter()
            .map(|(path, xml)| (path.as_str(), xml.as_str()))
            .collect();
        assert_eq!(
            symbols_in_linked_file(&projects, reads_foo),
            *expected,
            "{case}"
        );
        assert_eq!(
            symbols_in_linked_file(&projects, "let always = 1\n"),
            ["always"],
            "{case}: a file with no `#if`"
        );
        assert_eq!(
            symbols_in_linked_file(
                &projects,
                "let always = 1\n#if COMPILED\nlet compiled = 1\n#endif\n"
            ),
            ["always", "compiled"],
            "{case}: a file that reads only `COMPILED`"
        );
    }
}

#[test]
fn a_project_that_may_link_a_file_does_not_choose_its_language_version() {
    // The string `$$""" { """` needs F# 8, but `App.fsproj` selects F# 7. We can't
    // tell whether the project compiles `Lib.fs`, so parse the file as a standalone
    // file, with the newest language version.
    let xml = r#"<PropertyGroup><LangVersion>7.0</LangVersion></PropertyGroup>
      <ItemGroup>
        <Compile Include="../shared/Lib.fs" />
        <Compile Remove="../shared/Lib.fs" Condition="$([System.String]::Copy('x')) == 'x'" />
      </ItemGroup>"#;
    let lib_src = "let msg = $$\"\"\" { \"\"\"\nlet foo = 1\n";
    assert_eq!(
        symbols_in_linked_file(&[("app/App.fsproj", xml)], lib_src),
        ["foo", "msg"]
    );
}

#[test]
fn an_open_script_keeps_its_symbols_beside_a_project_with_unknown_files() {
    // A script is standalone unless we know that a project compiles it, so not knowing
    // which files `App.fsproj` compiles doesn't affect it.
    let tmp = TempDir::new().unwrap();
    let project = tmp.path().join("app").join("App.fsproj");
    let app = tmp.path().join("app").join("App.fs");
    let script = tmp.path().join("scripts").join("Run.fsx");
    write(
        &project,
        r#"<Project><ItemGroup><Compile Include="App.fs" Condition="$([System.String]::Copy('x')) == 'x'" /></ItemGroup></Project>"#,
    );
    write(&app, "let own = 1\n");
    let script_src = "#if INTERACTIVE\nlet interactive = 1\n#else\nlet compiled = 1\n#endif\n";
    write(&script, script_src);
    let mut state = crate::common::state().with_ownership_ceiling(tmp.path());
    assert!(state.workspace.project(&project).unwrap().items_uncertain);
    for (path, text) in [(&app, "let own = 1\n"), (&script, script_src)] {
        state
            .docs
            .insert(Uri::from_file_path(path).unwrap(), text.to_string());
    }
    assert_eq!(names(&run(&mut state, "")), ["interactive", "own"]);
}

#[test]
fn no_open_documents_returns_an_empty_list() {
    // Nothing open → nothing to search. Always `Some(empty)`, never `None`, so
    // a stale client symbol list clears rather than sticking.
    let mut state = crate::common::state();
    let symbols = run(&mut state, "anything");
    assert!(symbols.is_empty(), "{symbols:#?}");
}

#[test]
fn buffer_overlay_beats_disk_text() {
    // The open buffer's edits are searched, not the stale on-disk text:
    // disk says `diskSym`, the buffer says `bufferSym`.
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("P.fsproj");
    let a = tmp.path().join("A.fs");
    write(
        &proj,
        r#"<Project><ItemGroup><Compile Include="A.fs" /></ItemGroup></Project>"#,
    );
    write(&a, "let diskSym = 1\n");
    let a_uri = Uri::from_file_path(&a).unwrap();

    let mut state = crate::common::state();
    state
        .docs
        .insert(a_uri.clone(), "let bufferSym = 1\n".to_string());

    let symbols = run(&mut state, "");
    assert_eq!(names(&symbols), vec!["bufferSym"], "{symbols:#?}");
}

/// The CST parser runs panic-safely; the handler must survive arbitrary
/// buffers and queries rather than unwind through the request loop.
mod panic_safe {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn handler_never_panics(src in "(?s).{0,80}", query in ".{0,8}") {
            let mut state = crate::common::state();
            let uri = Uri::parse("inmemory:///Sample.fs").unwrap();
            state.docs.insert(uri, src);
            let _ = workspace_symbol::handle(&mut state, params(&query));
        }
    }
}

/// The response order is a function of the open buffers, not of the order the
/// server's map of them happens to iterate in (a `HashMap`, randomised per
/// instance): projects are searched in their open buffers' URI order. Six
/// one-file projects, so a random order passes by chance once in 720 runs.
#[test]
fn projects_are_searched_in_open_buffer_order() {
    let tmp = TempDir::new().unwrap();
    let mut state = crate::common::state();
    for i in 0..6 {
        let dir = tmp.path().join(format!("P{i}"));
        write(
            &dir.join(format!("P{i}.fsproj")),
            r#"<Project><ItemGroup><Compile Include="A.fs" /></ItemGroup></Project>"#,
        );
        let src = format!("module M{i}\nlet v{i} = {i}\n");
        write(&dir.join("A.fs"), &src);
        state
            .docs
            .insert(Uri::from_file_path(dir.join("A.fs")).unwrap(), src);
    }
    let uris: Vec<String> = run(&mut state, "")
        .iter()
        .map(|s| s.location.uri.to_string())
        .collect();
    assert_eq!(uris.len(), 6, "{uris:#?}");
    let mut sorted = uris.clone();
    sorted.sort();
    assert_eq!(uris, sorted);
}

/// A file's outline is computed once per parse (#1477): searching again with
/// nothing changed computes none, and editing one file's buffer computes that
/// file's alone, whose answer is the edited text's.
#[test]
fn an_outline_is_computed_once_per_parse() {
    use borzoi::handlers::outline_counts;
    let (_tmp, mut state, _a_uri, b_uri) = two_file_project();
    let first = run(&mut state, "");
    assert_eq!(names(&first), vec!["bar", "foo"], "{first:#?}");

    let before = outline_counts::computed();
    let second = run(&mut state, "");
    assert_eq!(
        outline_counts::computed() - before,
        0,
        "an unchanged search"
    );
    assert_eq!(second, first);

    state
        .docs
        .insert(b_uri.clone(), "module Other\n\nlet bar = 2".to_string());
    let before = outline_counts::computed();
    let third = run(&mut state, "");
    assert_eq!(outline_counts::computed() - before, 1, "one edited file");
    let bar = third.iter().find(|s| s.name == "bar").expect("bar");
    assert_eq!(bar.location.uri, b_uri);
    assert_eq!(bar.location.range.start.line, 2, "{third:#?}");
}

/// The outlines a state keeps with its parses answer as a fresh state does
/// (#1477): over an edit script on a file linked into two projects under
/// different defines and two files of their own, with non-ASCII names, each
/// `workspace/symbol` and `documentSymbol` answer of a state that has served
/// every step before equals, order included, that of a state holding the same
/// buffers which has served nothing.
#[test]
fn kept_outlines_answer_as_fresh_ones_over_an_edit_script() {
    use borzoi::handlers::document_symbol;
    use lsp_types::{DocumentSymbolParams, TextDocumentIdentifier};

    let tmp = TempDir::new().unwrap();
    let shared = tmp.path().join("Shared.fs");
    let a_own = tmp.path().join("A").join("AOwn.fs");
    let b_own = tmp.path().join("B").join("BOwn.fs");
    for (project, defines, own) in [("A", "FOO", "AOwn.fs"), ("B", "", "BOwn.fs")] {
        write(
            &tmp.path().join(project).join(format!("{project}.fsproj")),
            &format!(
                "<Project><PropertyGroup><DefineConstants>{defines}</DefineConstants>\
                 </PropertyGroup><ItemGroup><Compile Include=\"{own}\" />\
                 <Compile Include=\"../Shared.fs\" /></ItemGroup></Project>"
            ),
        );
    }
    let shared_text = "#if FOO\nlet fooOnly = 1\n#else\nlet elseOnly = 1\n#endif\n";
    write(&shared, shared_text);
    write(&a_own, "let aOwnSym = 1\n");
    write(&b_own, "let bOwnSym = 1\n");
    let uris = [&a_own, &b_own, &shared].map(|p| Uri::from_file_path(p).unwrap());
    let [a_uri, b_uri, shared_uri] = uris.clone();
    let steps: [(&Uri, &str); 6] = [
        (&a_uri, "let aOwnSym = 1\n"),
        (
            &shared_uri,
            "#if FOO\nlet fooOnlé = 1\n#else\nlet elseÖnly = 1\n#endif\n",
        ),
        (&a_uri, "let café = 1\nlet aOwnSym = 2\n"),
        (&shared_uri, shared_text),
        (&b_uri, "let bOwnSym = 1\n\nlet CAFÉ2 = 3\n"),
        (&a_uri, "let café = 1\nlet aOwnSym = 2\n"),
    ];
    let mut docs: Vec<(Uri, String)> = vec![
        (b_uri.clone(), "let bOwnSym = 1\n".to_string()),
        (shared_uri.clone(), shared_text.to_string()),
    ];
    let mut kept = crate::common::state().with_ownership_ceiling(tmp.path());
    for (uri, text) in &docs {
        kept.docs.insert(uri.clone(), text.clone());
    }
    for (step, (uri, text)) in steps.into_iter().enumerate() {
        docs.retain(|(held, _)| held != uri);
        docs.push((uri.clone(), text.to_string()));
        kept.docs.insert(uri.clone(), text.to_string());
        // One per request: an earlier one would leave it outlines to reuse.
        let fresh = || {
            let mut fresh = crate::common::state().with_ownership_ceiling(tmp.path());
            for (held, text) in &docs {
                fresh.docs.insert(held.clone(), text.clone());
            }
            fresh
        };
        for query in ["", "café", "ONLY", "sym", "ö"] {
            assert_eq!(
                run(&mut kept, query),
                run(&mut fresh(), query),
                "step {step}, query {query:?}"
            );
        }
        for uri in &uris {
            let ask = |state: &mut State| {
                document_symbol::handle(
                    state,
                    DocumentSymbolParams {
                        text_document: TextDocumentIdentifier { uri: uri.clone() },
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        partial_result_params: PartialResultParams::default(),
                    },
                )
            };
            assert_eq!(
                ask(&mut kept),
                ask(&mut fresh()),
                "step {step}, document symbols of {}",
                uri.as_str()
            );
        }
    }
    // The script reached what it exists for: the non-ASCII names, and each
    // project's branch of the linked file.
    let all = names(&run(&mut kept, "")).join(" ");
    for name in ["café", "CAFÉ2", "fooOnly", "elseOnly"] {
        assert!(all.split(' ').any(|n| n == name), "{name} in {all}");
    }
}
