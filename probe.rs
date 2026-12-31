//! Review probe.
use std::collections::HashSet;
use std::io::Write as _;
use borzoi_cst::directives::{PreprocError, SEEN, lex_with_symbols};
use crate::common::{fcs_all_diagnostics, fcs_ast_batch, fcs_parse_had_errors, fcs_tokens_raw_batch,
    is_trivia, par_map, parse_fcs_dump, rust_kind_name, NormalisedToken};

fn off(source: &str, line: u64, col: u64) -> usize {
    let mut at = 0;
    for _ in 1..line { at += source[at..].find('\n').map_or(source.len() - at, |i| i + 1); }
    at + source[at..].chars().scan(0, |u, c| { let b = *u; *u += c.len_utf16() as u64; Some((b, c.len_utf8())) })
        .take_while(|(b, _)| *b < col).map(|(_, l)| l).sum::<usize>()
}

fn find<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    match v {
        serde_json::Value::Object(m) => m.get(key).or_else(|| m.values().find_map(|v| find(v, key))),
        serde_json::Value::Array(a) => a.iter().find_map(|v| find(v, key)),
        _ => None,
    }
}

pub struct G {
    pub fcs_dirs: Vec<(String, usize)>,
    pub our_dirs: Vec<(String, usize)>,
    pub fcs_tokens: Vec<NormalisedToken>,
    pub our_tokens: Vec<NormalisedToken>,
    pub fcs_diags: Vec<(usize, usize, String)>,
    pub our_errs: Vec<(usize, usize, String)>,
    pub fcs_rejects: bool,
    pub we_reject: bool,
    pub parse_errs: Vec<String>,
}

pub fn g(source: &str) -> G {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").unwrap();
    tmp.write_all(source.as_bytes()).unwrap();
    let json = fcs_ast_batch(tmp.path());
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let dirs = find(&v, "ConditionalDirectives").unwrap_or(&serde_json::Value::Null);
    let mut fcs_dirs = Vec::new();
    if let Some(a) = dirs.as_array() {
        for d in a {
            let s = d.to_string();
            let kind = ["Elif", "If", "Else", "EndIf"].iter()
                .find(|k| s.starts_with(&format!("[\"{k}\"")) || s.starts_with(&format!("{{\"{k}\"")) || s.contains(&format!("\"Case\":\"{k}\"")))
                .map_or_else(|| s.clone(), |k| k.to_string());
            let end = find(d, "End").unwrap_or(&serde_json::Value::Null);
            let l = end.get("Line").and_then(|x| x.as_u64());
            let c = end.get("Col").or_else(|| end.get("Column")).and_then(|x| x.as_u64());
            match (l, c) { (Some(l), Some(c)) => fcs_dirs.push((kind, off(source, l, c))), _ => fcs_dirs.push((s, 0)) }
        }
    }
    let fcs_tokens = parse_fcs_dump(&fcs_tokens_raw_batch(tmp.path()), source);
    let fcs_diags = fcs_all_diagnostics(&json, source).into_iter().filter(|(_, _, s)| s == "Error")
        .map(|(r, m, _)| (r.start, r.end, m)).collect();
    SEEN.with(|s| s.borrow_mut().clear());
    let (mut our_tokens, mut our_errs) = (Vec::new(), Vec::new());
    for (t, span) in lex_with_symbols(source, &HashSet::new()) {
        match t {
            Ok(t) if is_trivia(&t) => {}
            Ok(t) => our_tokens.push(NormalisedToken { kind: rust_kind_name(&t), start: span.start, end: span.end }),
            Err(e) => { let r = e.reporting_span(span); let e: PreprocError = e; our_errs.push((r.start, r.end, e.diagnostic_message())); }
        }
    }
    let our_dirs = SEEN.with(|s| s.borrow().iter().map(|(k, e)| (k.to_string(), *e)).collect());
    let parse_errs: Vec<String> = borzoi_cst::parser::parse(source).errors.iter().map(|e| format!("{e:?}")).collect();
    G { fcs_dirs, our_dirs, fcs_tokens, our_tokens, fcs_diags, our_errs, fcs_rejects: fcs_parse_had_errors(&json), we_reject: !parse_errs.is_empty(), parse_errs }
}

#[test]
fn show() {
    let Ok(f) = std::env::var("PROBE_FILE") else { return };
    let cases: Vec<String> = serde_json::from_str(&std::fs::read_to_string(f).unwrap()).unwrap();
    for s in cases {
        let r = g(&s);
        println!("\n### {s:?}\n  F# {} | ours {}{}", if r.fcs_rejects {"REJECT"} else {"accept"}, if r.we_reject {"REJECT"} else {"accept"},
            if r.fcs_rejects != r.we_reject {"   <<<<<< VERDICT"} else {""});
        println!("  dirs {}", if r.fcs_dirs == r.our_dirs { "same".into() } else { format!("F# {:?}\n       us {:?}", r.fcs_dirs, r.our_dirs) });
        let k = |t: &[NormalisedToken]| t.iter().map(|t| format!("{}@{}", t.kind, t.start)).collect::<Vec<_>>().join(" ");
        println!("  toks {}", if r.fcs_tokens == r.our_tokens { "same".into() } else { format!("F# {}\n       us {}", k(&r.fcs_tokens), k(&r.our_tokens)) });
        println!("  F# diag {:?}\n  our pp  {:?}\n  our parse {:?}", r.fcs_diags, r.our_errs, r.parse_errs);
    }
}

/// A sweep: random runs of directive lines, closed so that valid files are common.
#[test]
fn sweep() {
    let Ok(n) = std::env::var("SWEEP_N") else { return };
    let n: usize = n.parse().unwrap();
    let mid = std::env::var("SWEEP_MID").is_ok();
    let cr = std::env::var("SWEEP_CR").is_ok();
    let bad = std::env::var("SWEEP_BAD").is_ok();
    let mut lines: Vec<&str> = vec!["#if U", "#if !U", "#elif U", "#elif !U", "#else", "#endif", "#else!", "#endif!", " #endif!", " #endifX", "#endif X", "#else X",
        "#endif\tX", "\t#endif!", "#elif\tU", "#if\t!U", "#elif", "#if", "#elif(U)", "#if(U)", "#endif // c", "#else//c", "/// #endif", "// #if",
        "#endif#else", "#nowarn \"40\"", " #if U // c", " #elseX", "#elseX", "#endifX", "#ifdef U", "#line 4", "#if U||(!U)"];
    if std::env::var("SWEEP_ODD").is_ok() { lines.extend(["#endif\u{a0}", "#else\u{a0}X", "#if\u{a0}U"]); }
    if bad { lines.extend(["#if (", "#if !(", "#elif (", "#elif !(", "#if", "#if //c", "#if U U", "#if !U (* c *)", "#if @", "#elif  "]); }
    if mid { lines.extend(["x #endif", "(* a *) #if U", "#else #if U", "#endif #else", "#else x #if U", "let q = 1;; #endif", "(* c *) #endif", "(* c *) #else"]); }
    let mut seed: u64 = 0x9E3779B97F4A7C15;
    let mut rnd = |m: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % m as u64) as usize };
    let mut cases = Vec::new();
    for _ in 0..n {
        let mut s = String::new();
        let len = 1 + rnd(5);
        let mut depth: i32 = 0;
        for i in 0..len {
            let l = lines[rnd(lines.len())];
            let t = l.trim_start();
            if t.starts_with("#if ") || t.starts_with("#if\t") { depth += 1 }
            if t == "#endif" || t.starts_with("#endif //") { depth -= 1 }
            s.push_str(l);
            s.push_str(if cr && rnd(6) == 0 { "\r" } else { "\n" });
            s.push_str(&format!("let a{i} = 1\n"));
        }
        let extra = depth.max(0) as usize + [0, 0, 0, 1][rnd(4)];
        for i in 0..extra { s.push_str(&format!("#endif\nlet b{i} = 1\n")); }
        cases.push(s);
    }
    cases.sort(); cases.dedup();
    let t0 = std::time::Instant::now();
    let rs = par_map(cases.len(), |i| g(&cases[i]));
    println!("{} cases in {:?}", cases.len(), t0.elapsed());
    let show = |name: &str, f: &dyn Fn(&G) -> bool| {
        let mut hit: Vec<&String> = cases.iter().zip(&rs).filter(|(_, r)| f(r)).map(|(c, _)| c).collect();
        hit.sort_by_key(|c| c.len());
        println!("== {name}: {}", hit.len());
        for h in hit.iter().take(14) { println!("   {h:?}"); }
    };
    if let Ok(f) = std::env::var("SWEEP_OUT") {
        let o: String = cases.iter().zip(&rs).map(|(c, r)| format!("{} {} {} {} {c:?}\n", r.fcs_rejects, r.we_reject, r.fcs_tokens == r.our_tokens, r.fcs_dirs == r.our_dirs)).collect();
        std::fs::write(f, o).unwrap();
    }
    println!("F# accepts {}", rs.iter().filter(|r| !r.fcs_rejects).count());
    show("we accept, F# rejects", &|r| r.fcs_rejects && !r.we_reject);
    show("we reject, F# accepts", &|r| !r.fcs_rejects && r.we_reject);
    show("directives differ, both accept", &|r| !r.fcs_rejects && !r.we_reject && r.fcs_dirs != r.our_dirs);
    show("tokens differ, both accept", &|r| !r.fcs_rejects && !r.we_reject && r.fcs_tokens != r.our_tokens);
    show("directives differ, both reject", &|r| r.fcs_rejects && r.we_reject && r.fcs_dirs != r.our_dirs);
    show("tokens differ, directives same, both reject", &|r| r.fcs_rejects && r.we_reject && r.fcs_dirs == r.our_dirs && r.fcs_tokens != r.our_tokens);
}

#[test]
fn quad() {
    if std::env::var("QUAD").is_err() { return }
    for w in ["#else ", "#endif ", "#if U\n", "#nowarn\n", "x #endif "] {
        for n in [2000usize, 4000, 8000, 16000] {
            let s = w.repeat(n);
            let t = std::time::Instant::now();
            let c = lex_with_symbols(&s, &HashSet::new()).count();
            println!("{w:?} x{n} ({} KB): {:?} items {c}", s.len()/1024, t.elapsed());
        }
    }
}
