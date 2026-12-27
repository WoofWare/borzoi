//! What sema answers in each program: one JSON line in ({"files":[{"name","text"}]}), one out:
//! rows [file, start, end, answer], with `file:offset` of the definition, or the Debug form for a library's.
use borzoi_assembly::Ecma335Assembly;
use borzoi_cst::parser::{parse, parse_sig};
use borzoi_cst::syntax::{AstNode, ImplFile, SigFile};
use borzoi_sema::*;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::PathBuf;
fn main() {
    let bytes: Vec<Vec<u8>> = std::env::args().skip(1).map(|p| std::fs::read(p).unwrap()).collect();
    let views: Vec<Ecma335Assembly> = bytes.iter().map(|b| Ecma335Assembly::parse(b).unwrap()).collect();
    let env = AssemblyEnv::from_views(&views).unwrap();
    let out = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let files: Vec<(String, String)> = v["files"].as_array().unwrap().iter()
            .map(|f| (f["name"].as_str().unwrap().into(), f["text"].as_str().unwrap().into())).collect();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut errors = 0;
            let parsed: Vec<(SourceFile, SyntaxRecovery)> = files.iter().map(|(n, s)| {
                if n.ends_with(".fsi") {
                    let p = parse_sig(s); errors += p.errors.len();
                    let r = SyntaxRecovery::of(&p);
                    (SourceFile::Sig(SigFile::cast(p.root).unwrap()), r)
                } else {
                    let p = parse(s); errors += p.errors.len();
                    let r = SyntaxRecovery::of(&p);
                    (SourceFile::Impl(ImplFile::cast(p.root).unwrap()), r)
                }
            }).collect();
            let paths: Vec<PathBuf> = files.iter().map(|(n, _)| PathBuf::from(n)).collect();
            let srcs: Vec<SourceFile> = parsed.iter().map(|(f, _)| f.clone()).collect();
            let q = qualified_names(&srcs, &paths);
            let pf: Vec<ProjectFile> = parsed.into_iter().zip(q).map(|((f, r), q)| ProjectFile::new(f, q, r)).collect();
            let proj = resolve_project_files(&pf, &env);
            let mut rows = Vec::new();
            for i in 0..files.len() {
                for (range, res) in proj.file(i).resolutions() {
                    let ans = match res {
                        Resolution::Deferred(_) | Resolution::Unresolved => continue,
                        Resolution::Item(_) | Resolution::EarlierFileType { .. } => proj.item_def(*res)
                            .map(|(f, d)| format!("{}:{}", files[f].0, usize::from(d.range.start()))).unwrap_or(format!("{res:?}")),
                        Resolution::Local(_) => proj.file(i).resolved_def(*res)
                            .map(|d| format!("{}:{}", files[i].0, usize::from(d.range.start()))).unwrap_or(format!("{res:?}")),
                        o => format!("{o:?}"),
                    };
                    rows.push(json!([files[i].0, usize::from(range.start()), usize::from(range.end()), ans]));
                }
            }
            json!({"rows": rows, "parse_errors": errors})
        }));
        writeln!(out.lock(), "{}", r.unwrap_or(json!({"panic": true}))).unwrap();
        out.lock().flush().unwrap();
    }
}
