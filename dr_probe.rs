//! Design-review probes.
use std::fs;
use std::path::{Path, PathBuf};

use borzoi::handlers::{definition, hover};
use borzoi::project_deferral::{FoldOutcome, FoldRefusal, SymbolSetsVerdict};
use borzoi::semantic::ProjectId;
use borzoi::server::State;
use borzoi::workspace::SymbolSet;
use lsp_types::*;

use crate::common::host_fs;

fn uri(path: &Path) -> Uri {
    <Uri as borzoi::uri::UriExt>::from_file_path(path).unwrap()
}

fn write(dir: &Path, files: &[(&str, &str)]) -> Vec<PathBuf> {
    let compile: String = files
        .iter()
        .map(|(n, _)| format!("<Compile Include=\"{n}\" />"))
        .collect();
    fs::write(
        dir.join("P.fsproj"),
        format!("<Project><ItemGroup>{compile}</ItemGroup></Project>"),
    )
    .unwrap();
    files
        .iter()
        .map(|(n, t)| {
            fs::write(dir.join(n), t).unwrap();
            dir.join(n)
        })
        .collect()
}

fn ask(state: &mut State, file: &Path, line: u32, col: u32) -> (String, String) {
    let at = TextDocumentPositionParams {
        text_document: TextDocumentIdentifier { uri: uri(file) },
        position: Position::new(line, col),
    };
    let d = definition::handle(
        state,
        GotoDefinitionParams {
            text_document_position_params: at.clone(),
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        },
    );
    let h = hover::handle(
        state,
        HoverParams {
            text_document_position_params: at,
            work_done_progress_params: Default::default(),
        },
    );
    (format!("{d:?}"), format!("{:?}", h.map(|h| h.contents)))
}

fn verdict(state: &mut State, dir: &Path) -> Option<SymbolSetsVerdict> {
    let id = ProjectId::new(&dir.join("P.fsproj"));
    let evaluation = state.workspace.evaluation_id(&id);
    match state.semantic.fold_outcome(&id, evaluation) {
        FoldOutcome::Refused(FoldRefusal::UndecidedSymbols { sets, .. }) => sets.as_deref().cloned(),
        other => panic!("{other:?}"),
    }
}

fn state_of(dir: &Path, files: &[PathBuf], told: Option<bool>) -> State {
    let mut state = crate::common::state().with_ownership_ceiling(dir);
    if let Some(v) = told {
        state.workspace = std::mem::take(&mut state.workspace).with_assumed_symbols(
            SymbolSet::new([("NET8_0".to_string(), v)].into_iter().collect()),
        );
    }
    for f in files {
        state
            .docs
            .insert(uri(f), host_fs::read_to_string(f).unwrap());
    }
    state
}

/// Where the sets disagree about the definition, what does the fallback say?
#[test]
fn fallback_where_sets_disagree() {
    for (label, a, b, line, col) in [
        ("open after local", "module A\n#if NET8_0\nlet x = 1\n#endif\nlet z = 0\n", "module B\nlet x = 2\nopen A\nlet y = x\n", 3, 8),
        ("namespace open", "namespace N\nmodule A =\n    let z = 0\n#if NET8_0\n    let x = 1\n#endif\n", "namespace N\nmodule B =\n    let x = 2\n    open A\n    let y = x\n", 4, 12),
        ("auto-open via open namespace", "namespace N\n[<AutoOpen>]\nmodule A =\n    let z = 0\n#if NET8_0\n    let x = 1\n#endif\n", "module B\nlet x = 2\nopen N\nlet y = x\n", 3, 8),
        ("lower-case active pattern, same namespace", "namespace N\n[<AutoOpen>]\nmodule A =\n    let z = 0\n#if NET8_0\n    let (|q|_|) (v: int) = Some v\n#endif\n", "namespace N\nmodule B =\n    let f v = match v with q -> q\n", 2, 32),
        ("pattern case", "module A\ntype T =\n    | P\n#if NET8_0\n    | q\n#endif\n", "module B\nlet x = 2\nopen A\nlet f v = match v with x -> x\n", 3, 28),
        ("active pattern/union Case as pattern binder", "[<AutoOpen>]\nmodule A\ntype T =\n    | P\n#if NET8_0\n    | Q\n#endif\n", "module B\nlet f v = match v with Q -> 1 | _ -> 2\nlet g Q = Q\n", 2, 10),
    ] {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = host_fs::canonicalize(tmp.path()).unwrap();
        let files = write(&dir, &[("A.fs", a), ("B.fs", b)]);
        println!("== {label}");
        for told in [None, Some(false), Some(true)] {
            let mut s = state_of(&dir, &files, told);
            println!("  {told:?}: {:?}", ask(&mut s, &files[1], line, col));
        }
    }
}

/// Does the recorded verdict outlive the text it was about?
#[test]
fn verdict_after_an_edit() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let files = write(
        &dir,
        &[
            ("A.fs", "module A\n#if NET8_0\n#endif\nlet a = 1\n"),
            ("B.fs", "module B\nlet b = A.a\n"),
        ],
    );
    let mut s = state_of(&dir, &files, None);
    let parses = |s: &mut State| {
        let State { semantic, workspace, docs, .. } = s;
        semantic
            .parses_for_project(&dir.join("P.fsproj"), workspace, docs)
            .is_some()
    };
    parses(&mut s);
    println!("before any request: {:?}", verdict(&mut s, &dir));
    println!("ask: {:?}", ask(&mut s, &files[1], 1, 10));
    println!("after: {:?}", verdict(&mut s, &dir));
    s.docs.insert(
        uri(&files[1]),
        "module B\n#if TRACE\n#endif\n#if NULLABLE\n#endif\n#if NET472\n#endif\n#if NET6_0\n#endif\n#if NET5_0\n#endif\nlet b = A.a\n".into(),
    );
    s.begin_generation();
    parses(&mut s);
    println!("after an edit to B that reads five more, no request: {:?}", verdict(&mut s, &dir));
    println!("ask: {:?}", ask(&mut s, &files[1], 11, 10));
    println!("then: {:?}", verdict(&mut s, &dir));
}

/// Six files, five conditional bindings in the first (the hover and hash-order
/// findings of round 3): many fresh states, asked twice each.
#[test]
fn fresh_states_agree() {
    let names = ["NET8_0", "TRACE", "NULLABLE", "NETSTANDARD2_0", "NET472"];
    let mut first = String::from("module M0\n");
    for (i, n) in names.iter().enumerate() {
        first.push_str(&format!("#if {n}\nlet only{i} = {i}\n#endif\n"));
    }
    first.push_str("#if !(NET8_0 || TRACE || NULLABLE || NETSTANDARD2_0 || NET472)\nlet none = 1\n#endif\nlet shared = 1\n");
    let rest: Vec<(String, String)> = (1..6)
        .map(|i| (format!("F{i}.fs"), format!("module M{i}\nlet shared = M{}.shared\n", i - 1)))
        .collect();
    let mut files: Vec<(&str, &str)> = vec![("F0.fs", &first)];
    files.extend(rest.iter().map(|(a, b)| (&**a, &**b)));
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let paths = write(&dir, &files);
    let mut seen = std::collections::BTreeMap::<_, u32>::new();
    for _ in 0..12 {
        let mut s = state_of(&dir, &paths, None);
        for _ in 0..2 {
            let (d, h) = ask(&mut s, &paths[5], 1, 17);
            *seen.entry((d.contains("F4.fs"), h.chars().skip(40).take(60).collect::<String>())).or_default() += 1;
        }
    }
    println!("distinct outcomes over 12 fresh states asked twice: {seen:?}");
}

/// The dearest projects the bound admits: every file reads every name.
#[test]
fn dearest_admitted() {
    let names = ["NET8_0", "TRACE", "NULLABLE", "NETSTANDARD2_0", "NET472"];
    for (k, n) in [(0, 128), (3, 128), (5, 32), (2, 256)] {
        let files: Vec<(String, String)> = (0..n)
            .map(|i| {
                let mut t = format!("module M{i}\n");
                for (j, name) in names[..k].iter().enumerate() {
                    t.push_str(&format!("#if {name}\nlet only{i}_{j} = {j}\n#endif\n"));
                }
                for f in 0..20 {
                    t.push_str(&format!("let f{f} (a: int) (b: int) =\n    let c = a + b\n    c + {f}\n"));
                }
                t.push_str(&if i == 0 { "let shared = 1\n".into() } else { format!("let shared = M{}.shared\n", i - 1) });
                (format!("F{i}.fs"), t)
            })
            .collect();
        let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (&**a, &**b)).collect();
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = host_fs::canonicalize(tmp.path()).unwrap();
        let paths = write(&dir, &refs);
        let last = files.last().unwrap().1.lines().count() as u32 - 1;
        let mut s = state_of(&dir, &paths[n - 1..], None);
        for what in ["first", "again"] {
            let t = std::time::Instant::now();
            let (d, _) = ask(&mut s, &paths[n - 1], last, if n > 100 { 20 } else { 18 });
            println!("dearest: {k} names, {n} files, {} readings, {what}: {:?}, answered {}", n << k, t.elapsed(), d.contains(".fs"));
        }
        let t = std::time::Instant::now();
        let found: usize = files.iter().map(|(_, t)| borzoi_cst::directives::names_in_conditions(t).len()).sum();
        println!("  scan of {} KB: {:?} ({found})", files.iter().map(|f| f.1.len()).sum::<usize>() / 1024, t.elapsed());
    }
}
