//! Hunt: every position of hand-written projects whose files read undecided
//! `#if` names, plain server vs servers told each assignment.

use std::collections::BTreeSet;
use std::fs;

use borzoi::handlers::{definition, hover};
use borzoi::server::State;
use borzoi::workspace::SymbolSet;
use lsp_types::{
    GotoDefinitionParams, HoverParams, PartialResultParams, Position, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
};
use tempfile::TempDir;

use crate::common::host_fs;

const UNDECIDED: [&str; 6] = [
    "NET8_0",
    "TRACE",
    "NULLABLE",
    "NET472",
    "NET6_0_OR_GREATER",
    "NETSTANDARD2_0",
];
const UNAVAILABLE: &str = "**No definition available**";

fn at(uri: &Uri, position: Position) -> TextDocumentPositionParams {
    TextDocumentPositionParams {
        text_document: TextDocumentIdentifier { uri: uri.clone() },
        position,
    }
}

fn answers(state: &mut State, uri: &Uri, position: Position) -> [Option<String>; 2] {
    let hover_first = std::env::var("HUNT_HOVER_FIRST").is_ok();
    let early = hover_first.then(|| {
        hover::handle(
            state,
            HoverParams {
                text_document_position_params: at(uri, position),
                work_done_progress_params: WorkDoneProgressParams::default(),
            },
        )
        .map(|hover| format!("{hover:?}"))
    });
    let d = match definition::handle(
        state,
        GotoDefinitionParams {
            text_document_position_params: at(uri, position),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        },
    ) {
        definition::DefinitionOutcome::Ready(None) => None,
        outcome => Some(format!("{outcome:?}")),
    };
    if let Some(h) = early {
        return [d, h];
    }
    let h = hover::handle(
        state,
        HoverParams {
            text_document_position_params: at(uri, position),
            work_done_progress_params: WorkDoneProgressParams::default(),
        },
    )
    .map(|hover| format!("{hover:?}"));
    [d, h]
}

fn said(a: &Option<String>) -> Option<String> {
    a.clone().filter(|a| !a.contains(UNAVAILABLE))
}

// ---- a tiny preprocessor, to know which lines each assignment skips ----

fn eval(expr: &str, defined: &dyn Fn(&str) -> bool) -> bool {
    let toks: Vec<String> = {
        let mut v = Vec::new();
        let b: Vec<char> = expr.chars().collect();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            if c.is_whitespace() {
                i += 1;
            } else if c == '&' || c == '|' {
                v.push(format!("{c}{c}"));
                i += 2;
            } else if c == '!' || c == '(' || c == ')' {
                v.push(c.to_string());
                i += 1;
            } else if c == '/' {
                break;
            } else {
                let s = i;
                while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_') {
                    i += 1;
                }
                if s == i {
                    i += 1;
                    continue;
                }
                v.push(b[s..i].iter().collect());
            }
        }
        v
    };
    fn or(t: &[String], p: &mut usize, d: &dyn Fn(&str) -> bool) -> bool {
        let mut l = and(t, p, d);
        while *p < t.len() && t[*p] == "||" {
            *p += 1;
            let r = and(t, p, d);
            l = l || r;
        }
        l
    }
    fn and(t: &[String], p: &mut usize, d: &dyn Fn(&str) -> bool) -> bool {
        let mut l = not(t, p, d);
        while *p < t.len() && t[*p] == "&&" {
            *p += 1;
            let r = not(t, p, d);
            l = l && r;
        }
        l
    }
    fn not(t: &[String], p: &mut usize, d: &dyn Fn(&str) -> bool) -> bool {
        if t[*p] == "!" {
            *p += 1;
            return !not(t, p, d);
        }
        if t[*p] == "(" {
            *p += 1;
            let v = or(t, p, d);
            *p += 1;
            return v;
        }
        let v = d(&t[*p]);
        *p += 1;
        v
    }
    let mut p = 0;
    or(&toks, &mut p, defined)
}

/// For each line: Some(true) code read, Some(false) code skipped, None a
/// directive line.
fn active_lines(text: &str, defined: &dyn Fn(&str) -> bool) -> Vec<Option<bool>> {
    // stack of (parent_active, this_branch_active, some_branch_taken)
    let mut stack: Vec<(bool, bool, bool)> = Vec::new();
    let mut out = Vec::new();
    let cur = |s: &Vec<(bool, bool, bool)>| s.last().map_or(true, |f| f.0 && f.1);
    for line in text.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("#if ") {
            let parent = cur(&stack);
            let v = parent && eval(rest, defined);
            stack.push((parent, v, v));
            out.push(None);
        } else if let Some(rest) = t.strip_prefix("#elif ") {
            let f = stack.last_mut().unwrap();
            let v = f.0 && !f.2 && eval(rest, defined);
            f.1 = v;
            f.2 |= v;
            out.push(None);
        } else if t.starts_with("#else") {
            let f = stack.last_mut().unwrap();
            f.1 = !f.2;
            f.2 = true;
            out.push(None);
        } else if t.starts_with("#endif") {
            stack.pop();
            out.push(None);
        } else {
            out.push(Some(cur(&stack)));
        }
    }
    out
}

fn names_of(files: &[&str]) -> Vec<String> {
    let mut names = BTreeSet::new();
    for f in files {
        for n in UNDECIDED {
            if f.lines().any(|l| {
                let t = l.trim_start();
                (t.starts_with("#if") || t.starts_with("#elif"))
                    && t.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w == n)
            }) {
                names.insert(n.to_string());
            }
        }
    }
    names.into_iter().collect()
}

#[derive(Default)]
struct Totals {
    projects: u64,
    positions: u64,
    plain_answers: u64,
    compared: u64,
    refused: u64,
    told_refused: u64,
    violations: Vec<String>,
    skipped_answers: Vec<String>,
}

fn run(shape: &str, files: &[&str], t: &mut Totals) {
    run_in(shape, files, t, None)
}

fn run_in(
    shape: &str,
    files: &[&str],
    t: &mut Totals,
    persistent: Option<(&std::path::Path, &mut State)>,
) {
    let names = names_of(files);
    let tmp = TempDir::new().unwrap();
    let mut fresh_plain = None;
    let (dir, plain): (std::path::PathBuf, &mut State) = match persistent {
        Some((d, p)) => (d.to_path_buf(), p),
        None => {
            let d = host_fs::canonicalize(tmp.path()).unwrap();
            fresh_plain = Some(crate::common::state().with_ownership_ceiling(&d));
            (d, fresh_plain.as_mut().unwrap())
        }
    };
    let project = dir.join("P.fsproj");
    let compile: String = (0..files.len())
        .map(|i| format!("<Compile Include=\"F{i}.fs\" />"))
        .collect();
    fs::write(
        &project,
        format!("<Project><PropertyGroup><DefineConstants>FOO</DefineConstants></PropertyGroup><ItemGroup>{compile}</ItemGroup></Project>"),
    )
    .unwrap();
    let alone_tmp = TempDir::new().unwrap();
    let alone_dir = host_fs::canonicalize(alone_tmp.path()).unwrap();
    let mut uris = Vec::new();
    for (i, text) in files.iter().enumerate() {
        let path = dir.join(format!("F{i}.fs"));
        fs::write(&path, text).unwrap();
        let ap = alone_dir.join(format!("F{i}.fs"));
        fs::write(&ap, text).unwrap();
        uris.push((
            <Uri as borzoi::uri::UriExt>::from_file_path(&path).unwrap(),
            <Uri as borzoi::uri::UriExt>::from_file_path(&ap).unwrap(),
        ));
    }
    let mut alone = crate::common::state().with_ownership_ceiling(&alone_dir);
    let assignments: Vec<Vec<(String, bool)>> = (0..1u32 << names.len())
        .map(|bits| {
            names
                .iter()
                .enumerate()
                .map(|(i, n)| (n.clone(), bits & (1 << i) != 0))
                .collect()
        })
        .collect();
    let mut told: Vec<State> = assignments
        .iter()
        .map(|a| {
            let mut s = crate::common::state().with_ownership_ceiling(&dir);
            s.workspace = std::mem::take(&mut s.workspace)
                .with_assumed_symbols(SymbolSet::new(a.iter().cloned().collect()));
            s
        })
        .collect();
    for (i, text) in files.iter().enumerate() {
        plain.docs.insert(uris[i].0.clone(), text.to_string());
        alone.docs.insert(uris[i].1.clone(), text.to_string());
        for s in &mut told {
            s.docs.insert(uris[i].0.clone(), text.to_string());
        }
    }
    t.projects += 1;
    let refused = {
        let State {
            semantic,
            workspace,
            docs,
            ..
        } = &mut *plain;
        semantic.parses_for_project(&project, workspace, docs).is_none()
    };
    if refused {
        t.refused += 1;
    }
    for (k, s) in told.iter_mut().enumerate() {
        let State {
            semantic,
            workspace,
            docs,
            ..
        } = s;
        if semantic.parses_for_project(&project, workspace, docs).is_none() {
            t.told_refused += 1;
            eprintln!("[{shape}] told {:?} REFUSES", assignments[k]);
        }
    }
    let mut nviol = 0;
    let dump = std::env::var("HUNT_DUMP").is_ok();
    for (i, text) in files.iter().enumerate() {
        let has_if = text.contains("#if");
        let actives: Vec<Vec<Option<bool>>> = assignments
            .iter()
            .map(|a| {
                active_lines(text, &|n: &str| {
                    n == "FOO" || a.iter().any(|(m, v)| m == n && *v)
                })
            })
            .collect();
        for (line, content) in text.lines().enumerate() {
            for col in 0..=content.len() {
                let pos = Position::new(line as u32, col as u32);
                t.positions += 1;
                let raw = answers(plain, &uris[i].0, pos);
                let given = raw.clone().map(|a| said(&a));
                if given.iter().all(Option::is_none) {
                    if dump {
                        let tolds: Vec<[Option<String>; 2]> = told
                            .iter_mut()
                            .map(|s| answers(s, &uris[i].0, pos).map(|a| said(&a)))
                            .collect();
                        if tolds.iter().any(|x| x[0].is_some() || x[1].is_some()) {
                            eprintln!("DECLINE [{shape}] F{i} {line}:{col} {content:?} raw {raw:?} told {tolds:?}");
                        }
                    }
                    continue;
                }
                if dump {
                    eprintln!("ANSWER [{shape}] F{i} {line}:{col} {content:?} {given:?}");
                }
                t.plain_answers += 1;
                let skipped_by: Vec<&Vec<(String, bool)>> = actives
                    .iter()
                    .zip(&assignments)
                    .filter(|(act, _)| act[line] == Some(false))
                    .map(|(_, a)| a)
                    .collect();
                if !skipped_by.is_empty() {
                    t.skipped_answers.push(format!(
                        "[{shape}] F{i} {line}:{col} {:?} skipped by {:?}: plain {:?}",
                        content, skipped_by, given
                    ));
                }
                let tolds: Vec<[Option<String>; 2]> = told
                    .iter_mut()
                    .map(|s| answers(s, &uris[i].0, pos).map(|a| said(&a)))
                    .collect();
                let mut given = given;
                if !has_if && given[1].is_some() {
                    let [_, ah] = answers(&mut alone, &uris[i].1, pos);
                    if given[1] == ah {
                        given[1] = None;
                    }
                }
                if let Some(h) = &given[1]
                    && h.contains(hover::DEPENDS_ON_SYMBOLS)
                {
                    let defs: BTreeSet<_> = tolds.iter().map(|x| x[0].clone()).collect();
                    let hovers: BTreeSet<_> = tolds.iter().map(|x| x[1].clone()).collect();
                    let ok = defs.len() == 1
                        && defs.iter().next().unwrap().is_some()
                        && hovers.len() > 1
                        && hovers.iter().any(Option::is_some);
                    if !ok {
                        nviol += 1;
                        t.violations.push(format!(
                            "[{shape}] F{i} {line}:{col} line {content:?}: DEPENDS hover not allowed; told defs {defs:?} hovers {hovers:?}"
                        ));
                    }
                    given[1] = None;
                }
                for (which, g) in given.iter().enumerate() {
                    let Some(g) = g else { continue };
                    t.compared += 1;
                    for (k, tt) in tolds.iter().enumerate() {
                        if tt[which].as_ref() != Some(g) {
                            nviol += 1;
                            t.violations.push(format!(
                                "[{shape}] F{i} {line}:{col} line {content:?} {}: plain {g}\n    told {:?}: {:?}",
                                ["DEF", "HOVER"][which],
                                assignments[k],
                                tt[which]
                            ));
                            break;
                        }
                    }
                }
            }
        }
    }
    eprintln!("[{shape}] names {names:?} refused {refused} violations {nviol}");
}

const SHAPES: &[(&str, &[&str])] = &[
    (
        "type-annotation",
        &["module M0\nlet f (x:\n#if NET8_0\n         int\n#else\n         string\n#endif\n      ) = x\nlet y = f\n"],
    ),
    (
        "list-comprehension",
        &["module M0\nlet l =\n    [ for i in 1..3 do\n#if TRACE\n        yield i\n#else\n        yield string i\n#endif\n    ]\nlet m = l\n"],
    ),
    (
        "module-rec",
        &[
            "#if NET8_0\nmodule rec M0\n#else\nmodule M0\n#endif\nlet b () = 1\nlet a () = b ()\nlet c () = d ()\nlet d () = 2\n",
            "module M1\nlet e = M0.a ()\n",
        ],
    ),
    (
        "namespace-twin",
        &[
            "#if NET8_0\nnamespace N1\n#else\nnamespace N2\n#endif\nmodule M =\n    let x = 1\n",
            "module M1\nlet y = N1.M.x\nlet z = N2.M.x\n",
            "module M2\nopen N1\nlet w = M.x\n",
        ],
    ),
    (
        "active-pattern",
        &["module M0\n#if TRACE\nlet (|Even|_|) x = if x % 2 = 0 then Some () else None\n#endif\nlet r =\n    match 3 with\n    | Even -> 1\n    | _ -> 0\n"],
    ),
    (
        "three-files-chain",
        &[
            "module M0\n#if NET8_0\nlet a = 1\n#else\nlet a = 2\n#endif\nlet same = 5\n",
            "module M1\nlet b = M0.a\nlet s = M0.same\n#if NULLABLE\nlet n = 1\n#endif\n",
            "module M2\nlet c = M1.b\nlet t = M1.s\nlet u = M0.same\n",
        ],
    ),
    (
        "too-many-names",
        &[
            "module M0\n#if NET8_0\n#endif\n#if TRACE\n#endif\n#if NULLABLE\n#endif\n#if NET472\n#endif\n#if NET6_0_OR_GREATER\n#endif\n#if NETSTANDARD2_0\nlet a = \"s\"\n#else\nlet a = 1\n#endif\nlet b = a\n",
            "module M1\nlet c = M0.b\nlet d = 1\nlet e = d\n",
        ],
    ),
    (
        "doc-one-branch",
        &[
            "module M0\n#if NET8_0\n/// Doc under NET8.\n#endif\nlet a = 1\nlet c = a\n",
            "module M1\nlet b = M0.a\n",
        ],
    ),
    (
        "doc-two-branches",
        &[
            "module M0\n#if NET8_0\n/// Doc A.\n#else\n/// Doc B.\n#endif\nlet a = 1\nlet c = a\n",
            "module M1\nlet b = M0.a\n",
        ],
    ),
    (
        "doc-then-directive",
        &[
            "module M0\n/// Doc.\n#if NET8_0\n#endif\nlet a = 1\nlet c = a\n",
            "module M1\nlet b = M0.a\n",
        ],
    ),
    (
        "doc-xml-param-branch",
        &[
            "module M0\n/// <summary>Sum.</summary>\n#if TRACE\n/// <param name=\"x\">The x.</param>\n#endif\nlet f (x: int) = x\nlet g = f 1\n",
            "module M1\nlet h = M0.f 2\n",
        ],
    ),
    (
        "doc-type-member",
        &[
            "module M0\ntype T() =\n#if NET8_0\n    /// Member doc.\n#endif\n    member _.P = 1\nlet t = T()\nlet p = t.P\n",
            "module M1\nlet q = M0.t.P\n",
        ],
    ),
    (
        "crlf",
        &[
            "module M0\r\n#if NET8_0\r\nlet a = 1\r\n#else\r\nlet a = \"s\"\r\n#endif\r\nlet b = a\r\nlet c = (1,\r\n#if TRACE\r\n         2,\r\n#endif\r\n         3)\r\n",
            "module M1\r\nlet d = M0.b\r\n",
        ],
    ),
    (
        "if-trailing-comment-tabs",
        &[
            "module M0\n#if NET8_0 // why\nlet a = 1\n#else\nlet a = 2\n#endif\n  #if\tTRACE\nlet b = a\n  #endif\nlet c = 3\n",
        ],
    ),
    (
        "fallback-foo",
        &[
            "module M0\n#if NET8_0\nlet a = 1\n#else\nlet a = \"s\"\n#endif\nlet p = (a, 2)\n",
            "module M1\n#if FOO\n#endif\nlet t = (M0.a, 1)\nlet u = [M0.a; M0.a]\nlet v = M0.a\nlet w = if true then M0.a else M0.a\nlet x = id M0.a\nlet y = (M0.a)\nlet z = fst M0.p\nlet f () = M0.a\n",
        ],
    ),
    (
        "fallback-skipped-under-bar",
        &[
            "module M0\n#if NET8_0\nlet a = 1\n#else\nlet a = \"s\"\n#endif\n",
            "module M1\n#if BAR\n#if NET8_0\n#endif\n#endif\nlet t = (M0.a, 1)\nlet u = [M0.a; M0.a]\nlet v = M0.a\n",
        ],
    ),
    (
        "fallback-none",
        &[
            "module M0\n#if NET8_0\nlet a = 1\n#else\nlet a = \"s\"\n#endif\n",
            "module M1\nlet t = (M0.a, 1)\nlet u = [M0.a; M0.a]\nlet v = M0.a\n",
        ],
    ),
    (
        "fallback-autoopen-operator",
        &[
            "[<AutoOpen>]\nmodule M0\n#if NET8_0\nlet (+) (a: int) (b: int) = string a\nlet id x = x + 1\n#endif\nlet q = 0\n",
            "module M1\n#if FOO\n#endif\nlet v = 1 + 2\nlet w = v\nlet i = id 3\nlet j = (id 3, 4)\n",
        ],
    ),
    (
        "pattern-case-or-var-open",
        &[
            "module M0\n#if NET8_0\ntype U = A | B\n#endif\nlet v = 0\n",
            "module M1\nopen M0\nlet f x =\n    match x with\n    | A -> A\n",
        ],
    ),
    (
        "pattern-case-or-var-autoopen",
        &[
            "[<AutoOpen>]\nmodule M0\n#if NET8_0\ntype U = A | B\n#endif\nlet v = 0\n",
            "module M1\nlet f x =\n    match x with\n    | A -> A\nlet g = v\n",
        ],
    ),
    (
        "pattern-case-or-var-autoopen-foo",
        &[
            "[<AutoOpen>]\nmodule M0\n#if NET8_0\ntype U = A | B\n#endif\nlet v = 0\n",
            "module M1\n#if FOO\nlet f x =\n    match x with\n    | A -> A\n#endif\nlet g = v\n",
        ],
    ),
    (
        "autoopen-shadow",
        &[
            "[<AutoOpen>]\nmodule M0\n#if NET8_0\nlet x = \"s\"\n#endif\nlet v = 0\n",
            "module M1\nlet z = x\nlet y x = x\nlet w = v\n",
        ],
    ),
    (
        "tuple-comma",
        &[
            "module M0\nlet u = (1, 2\n#if NET8_0\n         , 3\n#else\n         , \"s\"\n#endif\n         )\nlet v = u\n",
            "module M1\nlet w = M0.u\nlet z = M0.v\n",
        ],
    ),
    (
        "list-element",
        &["module M0\nlet xs = [ 1\n#if TRACE\n           ; 2\n#endif\n           ; 3 ]\nlet n = List.length xs\n"],
    ),
    (
        "record-field",
        &["module M0\ntype R =\n    { A: int\n#if NET8_0\n      B: string\n#endif\n    }\nlet r = { A = 1\n#if NET8_0\n          B = \"\"\n#endif\n        }\nlet a = r.A\n"],
    ),
    (
        "open",
        &[
            "module M0\nmodule X =\n    let f (x: int) = x\nmodule Y =\n    let f (x: string) = x\n",
            "module M1\nopen M0\n#if TRACE\nopen X\n#else\nopen Y\n#endif\nlet g = f\nlet h = X.f 1\n",
        ],
    ),
    (
        "open-only-one",
        &[
            "module M0\nmodule X =\n    let f (x: int) = x\nlet f (x: string) = x\n",
            "module M1\nopen M0\n#if TRACE\nopen X\n#endif\nlet g = f\n",
        ],
    ),
    (
        "nested-module",
        &[
            "module M0\n#if NET8_0\nmodule Inner =\n    let z = 1\n#endif\nlet w = 2\n",
            "module M1\nlet a = M0.w\n#if NET8_0\nlet b = M0.Inner.z\n#endif\n",
        ],
    ),
    (
        "twin-module",
        &[
            "module M0\n#if NET8_0\nmodule X =\n    let z = 1\n    let y = z\n#else\nmodule X =\n    let z = \"s\"\n    let q = 2\n#endif\nlet w = X.z\n",
            "module M1\nlet a = M0.X.z\nlet b = M0.w\n",
        ],
    ),
    (
        "twin-top-module",
        &[
            "#if NET8_0\nmodule A\n#else\nmodule B\n#endif\nlet x = 1\nlet y = x\n",
            "module M1\nlet q = 3\n",
        ],
    ),
    (
        "union-case",
        &["module M0\ntype U =\n    | A\n#if NULLABLE\n    | B of int\n#endif\n    | C\nlet c = C\nlet f u =\n    match u with\n    | A -> 1\n#if NULLABLE\n    | B n -> n\n#endif\n    | C -> 3\n"],
    ),
    (
        "type-twin",
        &[
            "module M0\n#if TRACE\ntype T = { X: int }\n#else\ntype T = { X: string }\n#endif\nlet t = { X = Unchecked.defaultof<_> }\n",
            "module M1\nlet u : M0.T = M0.t\nlet x = u.X\n",
        ],
    ),
    (
        "param",
        &["module M0\nlet f (a: int)\n#if TRACE\n      (b: int)\n#endif\n      = a\nlet r = f 1\n"],
    ),
    (
        "let-rec-and",
        &["module M0\nlet rec even n = if n = 0 then true else odd (n - 1)\n#if NET8_0\nand odd n = if n = 0 then false else even (n - 1)\n#else\nand odd (n: int) = n > 3\n#endif\nlet e = even 4\n"],
    ),
    (
        "match-arm",
        &["module M0\nlet h x =\n    match x with\n#if TRACE\n    | 0 -> \"zero\"\n#endif\n    | y -> string y\n"],
    ),
    (
        "class",
        &["module M0\ntype C() =\n    member _.P = 1\n#if NET8_0\n    member _.Q = \"q\"\n#else\n    member _.Q = 2\n#endif\nlet c = C()\nlet q = c.Q\nlet p = c.P\n"],
    ),
    (
        "attribute",
        &["module M0\nopen System\n#if TRACE\n[<Obsolete>]\n#endif\nlet old = 1\n[<\n#if NET8_0\n  Obsolete\n#else\n  CLSCompliant(true)\n#endif\n  >]\nlet older = 2\nlet u = old + older\n"],
    ),
    (
        "nested-if",
        &["module M0\n#if NET8_0\n#if TRACE\nlet k = 1\n#else\nlet k = \"a\"\n#endif\n#else\nlet k = 2.0\n#endif\nlet kk = k\n"],
    ),
    (
        "conditions",
        &["module M0\n#if NET8_0 && !TRACE\nlet a = 1\n#else\nlet a = 2\n#endif\n#if NET472 || NET6_0_OR_GREATER\nlet b = a\n#endif\n#if !(NULLABLE)\nlet c = a\n#endif\nlet d = a\n"],
    ),
    (
        "under-another-name",
        &["module M0\nlet a = 1\n#if BAR\n#if TRACE\nlet a = \"t\"\n#endif\n#endif\n#if FOO\n#if NET8_0\nlet a = 2.0\n#endif\n#endif\nlet b = a\n"],
    ),
    (
        "elif",
        &["module M0\n#if NET8_0\nlet e = 1\n#elif TRACE\nlet e = \"t\"\n#else\nlet e = 2.0\n#endif\nlet f = e\n"],
    ),
    (
        "shadow",
        &[
            "module M0\nlet a = 1\n#if NET8_0\nlet a = \"s\"\n#endif\nlet b = a\n",
            "module M1\n#if FOO\nlet c = 1\n#endif\nlet d = M0.a\nopen M0\nlet e = a\n",
        ],
    ),
    (
        "shadow-local-open",
        &[
            "module M0\n#if NET8_0\nlet x = \"s\"\n#endif\nlet y = 2\n",
            "module M1\nlet x = 1\nopen M0\nlet z = x\n",
        ],
    ),
    (
        "shadow-local-open-if-foo",
        &[
            "module M0\n#if NET8_0\nlet x = \"s\"\n#endif\nlet y = 2\n",
            "module M1\n#if FOO\nlet x = 1\n#endif\nopen M0\nlet z = x\n",
        ],
    ),
    (
        "expr-inside",
        &["module M0\nlet f x =\n    let y =\n#if TRACE\n        x + 1\n#else\n        x - 1\n#endif\n    y * 2\nlet g = f 3\n"],
    ),
    (
        "string-comment",
        &["module M0\n// #if TRACE\n(* #if NULLABLE *)\nlet s = \"#if NET8_0\"\n#if NET8_0\nlet t = s\n#endif\nlet u = s\n"],
    ),
    (
        "if-in-tuple-element",
        &["module M0\nlet p = (\n#if NET8_0\n         1\n#else\n         \"one\"\n#endif\n         , 2)\nlet fst' = fst p\n"],
    ),
    (
        "if-in-app-arg",
        &["module M0\nlet f a b = a + b\nlet r = f 1\n#if TRACE\n          2\n#else\n          3\n#endif\nlet s = r\n"],
    ),
    (
        "member-sig-only",
        &["module M0\ntype I =\n#if NET8_0\n    abstract M : int -> int\n#else\n    abstract M : string -> int\n#endif\nlet call (i: I) = i.M\n"],
    ),
];

#[test]
fn hunt_all_shapes() {
    let mut t = Totals::default();
    let only = std::env::var("HUNT_ONLY").ok();
    for (shape, files) in SHAPES {
        if only.as_deref().is_some_and(|o| o != *shape) {
            continue;
        }
        if std::env::var("HUNT_FOO").is_ok() {
            let owned: Vec<String> = files
                .iter()
                .map(|f| {
                    if f.contains("#if") {
                        f.to_string()
                    } else {
                        let (first, rest) = f.split_once('\n').unwrap();
                        format!("{first}\n#if FOO\n#endif\n{rest}")
                    }
                })
                .collect();
            let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
            run(&format!("foo:{shape}"), &refs, &mut t);
        } else {
            run(shape, files, &mut t);
        }
    }
    if std::env::var("HUNT_EDIT").is_ok() {
        let tmp = TempDir::new().unwrap();
        let dir = host_fs::canonicalize(tmp.path()).unwrap();
        let mut plain = crate::common::state().with_ownership_ceiling(&dir);
        let mut order: Vec<usize> = (0..SHAPES.len()).collect();
        // a second pass in reverse, so every shape follows another
        order.extend((0..SHAPES.len()).rev());
        for k in order {
            let (shape, files) = SHAPES[k];
            if files.len() > 2 {
                continue;
            }
            let mut two: Vec<&str> = files.to_vec();
            if two.len() == 1 {
                two.push("module M1\nlet zz = M0.zz0\n");
            }
            run_in(&format!("edit:{shape}"), &two, &mut t, Some((&dir, &mut plain)));
        }
    }
    eprintln!("==== SKIPPED-CODE ANSWERS ({}) ====", t.skipped_answers.len());
    for s in &t.skipped_answers {
        eprintln!("{s}");
    }
    eprintln!("==== VIOLATIONS ({}) ====", t.violations.len());
    for v in &t.violations {
        eprintln!("{v}");
    }
    eprintln!(
        "projects {} refused {} told_refused {} positions {} plain_answers {} compared {}",
        t.projects, t.refused, t.told_refused, t.positions, t.plain_answers, t.compared
    );
}
