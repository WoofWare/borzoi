//! THROWAWAY prototype for docs/cross-project-references-plan.md (#175).
//! `xproj measure ROOT TARGET` and `xproj fcs OUT TARGET DEPENDENT...`.
#![allow(clippy::all, clippy::disallowed_methods, clippy::disallowed_types)]
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use borzoi::handlers::served_records;
use borzoi::sdk_discovery::HostfxrHelper;
use borzoi::semantic::ProjectId;
use borzoi_corpus_diff::*;
use borzoi_sema::{AssemblyEnv, EntityHandle, Resolution};
use borzoi_assembly::{Member, UnionCases, FsharpSourceRange};

#[cfg(unix)]
#[path = "../../lsp/src/hostfxr_helper.rs"]
mod hostfxr_helper;

fn rss() -> (u64, u64) {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    let get = |k: &str| {
        s.lines().find(|l| l.starts_with(k)).unwrap().split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() / 1024
    };
    (get("VmRSS:"), get("VmHWM:"))
}

type Pos = (String, u32, u32);
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Decl(Pos),
    Case(Pos, String),
    /// Resolved into an assembly, with no recorded place.
    NoPlace(&'static str),
}
fn pos(r: &FsharpSourceRange) -> Pos {
    (r.file.clone(), r.start_line, r.start_column)
}
fn asm_of(env: &AssemblyEnv, h: EntityHandle) -> String {
    env.entity(h).assembly.name.clone()
}
/// The assembly that declares what `res` names, and its key.
fn key_of(env: &AssemblyEnv, res: Resolution) -> Option<(String, Key)> {
    Some(match res {
        Resolution::Entity(h) => (
            asm_of(env, h),
            env.entity(h).definition_range.as_ref().map_or(Key::NoPlace("entity"), |r| Key::Decl(pos(r))),
        ),
        Resolution::Member { parent, idx } => {
            let k = match env.member_at(parent, idx) {
                Member::Method(m) => m.definition_range.as_deref().map_or(
                    if env.entity(parent).kind == borzoi_assembly::EntityKind::Module { Key::NoPlace("module-value") } else { Key::NoPlace("method") },
                    |r| Key::Decl(pos(r)),
                ),
                Member::Field(_) => Key::NoPlace("field"),
                Member::Property(_) => Key::NoPlace("property"),
                Member::Event(_) => Key::NoPlace("event"),
            };
            (asm_of(env, parent), k)
        }
        Resolution::UnionCase { union, case } => {
            let e = env.entity(union);
            let name = match &e.union_cases {
                UnionCases::Known(c) => c[case.index()].name.clone(),
                UnionCases::Unknowable => "?".into(),
            };
            (asm_of(env, union), e.definition_range.as_ref().map_or(Key::NoPlace("case"), |r| Key::Case(pos(r), name)))
        }
        _ => return None,
    })
}
fn helper() -> HostfxrHelper {
    HostfxrHelper::at(std::env::current_exe().unwrap()).into()
}
fn props() -> HashMap<String, String> {
    std::env::var("XPROJ_PROPS").unwrap_or_default().split(';').filter_map(|p| p.split_once('=')).map(|(a, b)| (a.into(), b.into())).collect()
}

fn measure(root: &Path, target: &Path) {
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
    let mut ws = workspace_with(props(), helper());
    let mut sem = corpus_semantic_state();
    if std::env::var_os("XPROJ_ASMCACHE").is_some() {
        sem.set_assembly_cache(borzoi::assembly_cache::AssemblyCache::from_env());
    }
    let mut docs = borzoi::vfs::Vfs::new();
    println!("start rss {:?} MB", rss());
    let t = Instant::now();
    let all = collect_fsprojs(root);
    println!("walk: {} fsproj in {:.0} ms", all.len(), ms(t));
    let t = Instant::now();
    let mut facts = Vec::new();
    for p in &all {
        let t1 = Instant::now();
        let r = ws.project(p).map(|x| (x.items.len(), x.items_uncertain));
        facts.push((p.clone(), r, ms(t1)));
    }
    println!("not evaluated {}, items uncertain {}", facts.iter().filter(|f| f.1.is_none()).count(), facts.iter().filter(|f| f.1.is_some_and(|x| x.1)).count());
    println!("evaluate all: {:.0} ms, rss {:?}", ms(t), rss());
    let t = Instant::now();
    let mut dependents = Vec::new();
    let mut unsure = Vec::new();
    for p in &all {
        let obs = ws.reads_begin();
        let g = ws.project_graph(p, &obs);
        let _ = obs.finish();
        let reaches = g.nodes.iter().any(|n| n.path == target);
        let direct = g.nodes.first().is_some_and(|n| n.references.iter().any(|e| e.target == target));
        let doubt = g.nodes.iter().any(|n| n.references_uncertain || n.references_incomplete);
        if reaches && p != target { dependents.push((p.clone(), direct)); }
        else if doubt && p != target { unsure.push(p.clone()); }
    }
    println!("graphs of all: {:.0} ms; {} dependents ({} direct), {} more whose references aren't certain", ms(t), dependents.len(), dependents.iter().filter(|d| d.1).count(), unsure.len());
    for u in &unsure { println!("   unsure {}", u.strip_prefix(root).unwrap_or(u).display()); }
    println!("| project | files | lines | resolve ms | infer ms | index ms | records | into target | rss MB |");
    let mut order = vec![(target.to_path_buf(), true)];
    order.extend(dependents.iter().cloned());
    let mut uses: HashMap<Key, Vec<(usize, usize, borzoi_cst::syntax::TextRange)>> = HashMap::new();
    let target_asm = std::env::var("XPROJ_ASM").unwrap_or_else(|_| target.file_stem().unwrap().to_string_lossy().into_owned());
    let (mut tr, mut ti, mut tx) = (0.0, 0.0, 0.0);
    let mut loaded = Vec::new();
    for (i, (p, _)) in order.iter().enumerate() {
        let short = p.strip_prefix(root).unwrap_or(p).display().to_string();
        let t = Instant::now();
        let Some((resolved, env)) = sem.resolved_project_and_env_for(p, &mut ws, &docs) else {
            let id = ProjectId::new(p);
            let why = format!("{:?}", sem.fold_outcome(&id, ws.evaluation_id(&id)));
            println!("| {short} | not loaded after {:.0} ms: {} |", ms(t), &why[..why.len().min(300)]);
            continue;
        };
        let r = ms(t);
        let t = Instant::now();
        let inf = sem.inferred_prefix_for(p, usize::MAX, &mut ws, &docs).unwrap();
        let n = ms(t);
        let t = Instant::now();
        let parses = inf.prefix().parses().clone();
        let mut into = 0;
        let mut recs = 0;
        for f in 0..resolved.len() {
            if parses.files()[f].file.as_impl().is_none() { continue; }
            for (range, res) in served_records(resolved.file(f), inf.inference().file(f), &parses.texts()[f]) {
                recs += 1;
                if let Some((asm, k)) = key_of(&env, res) && asm == target_asm {
                    into += 1;
                    uses.entry(k).or_default().push((i, f, range));
                }
            }
        }
        let x = ms(t);
        if i > 0 { tr += r; ti += n; tx += x; }
        let lines: usize = parses.texts().iter().map(|t| t.lines().count()).sum();
        println!("| {short} | {} | {lines} | {r:.0} | {n:.0} | {x:.0} | {recs} | {into} | {} | shortfall {}", resolved.len(), rss().0, inf.prefix().reference_shortfall().map_or("none".into(), |s| { let s = format!("{s:?}"); s[..s.len().min(160)].to_string() }));
        if std::env::var_os("XPROJ_DROP").is_some() { drop((resolved, env, inf, parses)); sem.drop_every_env(); println!("   after dropping it: {:?} MB", rss()); continue; }
        loaded.push(p.clone());
    }
    if loaded.is_empty() { return; }
    println!("dependents cold: resolve {tr:.0} ms, infer {ti:.0} ms, index {tx:.0} ms; rss/peak {:?}", rss());
    println!("keys: {} distinct with a place", uses.keys().filter(|k| !matches!(k, Key::NoPlace(_))).count());
    let mut noplace: BTreeMap<_, usize> = BTreeMap::new();
    for (k, v) in &uses { if let Key::NoPlace(w) = k { *noplace.entry(*w).or_default() += v.len(); } }
    println!("records into the target with no place, by kind: {noplace:?}");
    // Warm: nothing changed, answer again from the cached folds, scanning records.
    let probe = uses.iter().filter(|(k, _)| matches!(k, Key::Decl(_))).max_by_key(|(_, v)| v.len()).map(|(k, _)| k.clone()).unwrap();
    for round in 0..3 {
        let t = Instant::now();
        // one request is one generation
        let now = borzoi::vfs::Nanos(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as i128);
        docs.begin_generation(now);
        ws.begin_generation(now);
        sem.begin_generation();
        let mut hits = 0;
        for p in loaded.iter().skip(1) {
            let inf = sem.inferred_prefix_for(p, usize::MAX, &mut ws, &docs).unwrap();
            let env = Arc::clone(inf.prefix().env());
            let parses = inf.prefix().parses().clone();
            for f in 0..inf.prefix().resolved().len() {
                if parses.files()[f].file.as_impl().is_none() { continue; }
                let file = inf.prefix().resolved().file(f);
                let mut any = false;
                for res in file.resolutions().values().chain(file.attribute_resolutions().values()) {
                    if key_of(&env, *res).is_some_and(|(_, k)| k == probe) { any = true; break; }
                }
                if let Some(i) = inf.inference().file(f) { any |= i.member_resolutions().values().any(|r| key_of(&env, *r).is_some_and(|(_, k)| k == probe)); }
                if !any { continue; }
                hits += served_records(file, inf.inference().file(f), &parses.texts()[f]).iter().filter(|(_, r)| key_of(&env, *r).is_some_and(|(_, k)| k == probe)).count();
            }
        }
        sem.end_generation();
        docs.end_generation();
        ws.end_generation();
        println!("warm {round}: {:.0} ms, {hits} uses of {probe:?}", ms(t));
    }
    // A plain text search for the names, which could rule projects out.
    let t = Instant::now();
    let mut words: Vec<HashSet<String>> = Vec::new();
    for p in loaded.iter().skip(1) {
        let mut w = HashSet::new();
        for text in sem.parses_for_project(p, &mut ws, &docs).unwrap().texts() {
            for tok in text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '\'')) { if !tok.is_empty() { w.insert(tok.to_string()); } }
        }
        words.push(w);
    }
    println!("word sets of every dependent: {:.0} ms", ms(t));
}

fn fcs(out: &Path, target: &Path, dependents: &[PathBuf]) {
    let opts = LoadOptions { limits: Default::default(), build_properties: props(), hostfxr_helper: helper() };
    let t_dir = std::env::var("XPROJ_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|_| target.parent().unwrap().to_path_buf());
    let target_asm = std::env::var("XPROJ_ASM").unwrap_or_else(|_| target.file_stem().unwrap().to_string_lossy().into_owned());
    use std::io::Write;
    let mut tsv = std::io::BufWriter::new(std::fs::File::create(out).unwrap());
    writeln!(tsv, "project\tfile\tstart\tkind\tvkind\tname\ttext\tdefinition\tctor\tdecl\tours").unwrap();
    let mut oracle = UsesProjectOracle::default();
    for p in dependents {
        let t = Instant::now();
        let l = match load_lsp_project_with_options(p, &opts) { Ok(l) => l, Err(e) => { println!("{}: SKIP {:?}", p.display(), e); continue } };
        // inference, from a second state over the same inputs
        let mut ws = workspace_with(props(), helper());
        let mut sem = corpus_semantic_state();
        let docs = borzoi::vfs::Vfs::new();
        let inf = sem.inferred_prefix_for(p, usize::MAX, &mut ws, &docs).unwrap();
        let env = Arc::clone(inf.prefix().env());
        let json = match oracle.uses_project(&l) { Ok(j) => j, Err(e) => { println!("{}: FCS {:?}", p.display(), e); continue } };
        #[derive(serde::Deserialize)] #[allow(non_snake_case)] struct P { Line: u32, Col: u32 }
        #[derive(serde::Deserialize)] #[allow(non_snake_case)] struct R { File: String, Start: P }
        #[derive(serde::Deserialize)] #[allow(non_snake_case)] struct V { Kind: Option<String> }
        #[derive(serde::Deserialize)] #[allow(non_snake_case)] struct U { Range: R, DeclRange: Option<R>, SymbolName: String, SymbolKind: Option<String>, IsFromDefinition: bool, IsConstructor: Option<bool>, Assembly: Option<String>, Value: Option<V> }
        #[derive(serde::Deserialize)] #[allow(non_snake_case)] struct F { Path: String, Uses: Vec<U> }
        #[derive(serde::Deserialize)] #[allow(non_snake_case)] struct D { Files: Vec<F> }
        let raw: D = serde_json::from_str(&json).unwrap();
        let sources: Vec<_> = l.parses.paths().iter().cloned().zip(l.parses.texts().iter().cloned()).collect();
        let parsed = parse_project_uses(&json, &sources).unwrap();
        let errors: usize = parsed.iter().map(|f| f.error_diagnostics().count()).sum();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for (rf, pf) in raw.Files.iter().zip(&parsed) {
            assert_eq!(Path::new(&rf.Path), pf.path);
            let idx = inf.prefix().parses().index_of(&pf.path).unwrap();
            let text = &inf.prefix().parses().texts()[idx];
            let served: HashMap<(usize, usize), Resolution> = if inf.prefix().parses().files()[idx].file.as_impl().is_some() {
                served_records(inf.prefix().resolved().file(idx), inf.inference().file(idx), text).into_iter().map(|(r, x)| ((usize::from(r.start()), usize::from(r.end())), x)).collect()
            } else { HashMap::new() };
            let by_end: HashMap<usize, Resolution> = served.iter().map(|((_, e), r)| (*e, *r)).collect();
            for (ru, pu) in rf.Uses.iter().zip(&pf.uses) {
                if ru.Assembly.as_deref() != Some(target_asm.as_str()) { continue; }
                let decl = ru.DeclRange.as_ref();
                let ours = match served.get(&(pu.start, pu.end)).or_else(|| by_end.get(&pu.end)) {
                    _ if pf.path.extension().is_some_and(|e| e == "fsi") => "in-signature".to_string(),
                    None => "silent".to_string(),
                    Some(Resolution::Deferred(r)) => format!("declined:{r:?}"),
                    Some(Resolution::Unresolved) => "unresolved".into(),
                    Some(r) => match key_of(&env, *r) {
                        None => "in-project".to_string(),
                        Some((a, _)) if a != target_asm => format!("other-assembly:{a}"),
                        Some((_, Key::NoPlace(w))) => format!("no-place:{w}"),
                        Some((_, Key::Case(_, n))) => if n == ru.SymbolName { "case".into() } else { format!("wrong-case:{n}") },
                        Some((_, Key::Decl(d))) => match decl {
                            Some(x) if (x.File.as_str(), x.Start.Line, x.Start.Col) == (d.0.as_str(), d.1, d.2) => "same-place".into(),
                            Some(x) => format!("other-place:{}:{}:{} not {}:{}:{}", d.0.rsplit('/').next().unwrap(), d.1, d.2, x.File.rsplit('/').next().unwrap(), x.Start.Line, x.Start.Col),
                            None => "fcs-no-decl".into(),
                        },
                    },
                };
                let kind = ru.SymbolKind.clone().unwrap_or("?".into());
                let vk = ru.Value.as_ref().and_then(|v| v.Kind.clone()).unwrap_or_default();
                let bucket = ours.split(':').next().unwrap().to_string();
                *counts.entry(format!("{kind}/{vk}{} {bucket}", if ru.IsConstructor == Some(true) { "/ctor" } else { "" })).or_default() += 1;
                let d = decl.map_or("-".into(), |x| format!("{}:{}:{}", x.File, x.Start.Line, x.Start.Col));
                let txt = text.get(pu.start..pu.end).unwrap_or("?").replace(['\n', '\t', '\r'], " ");
                writeln!(tsv, "{}\t{}\t{}\t{kind}\t{vk}\t{}\t{txt}\t{}\t{}\t{d}\t{ours}", p.file_stem().unwrap().to_string_lossy(), pf.path.file_name().unwrap().to_string_lossy(), pu.start, ru.SymbolName, ru.IsFromDefinition, ru.IsConstructor.unwrap_or(false)).unwrap();
            }
        }
        for f in &parsed { for e in f.error_diagnostics().take(1) { println!("   error {} {}", f.path.file_name().unwrap().to_string_lossy(), e.message.chars().take(200).collect::<String>()); } }
        println!("== {} ({:.0} s, {} files, {errors} FCS errors)", p.file_stem().unwrap().to_string_lossy(), t.elapsed().as_secs_f64(), l.parses.len());
        for (k, v) in counts { println!("   {v:7} {k}"); }
        tsv.flush().unwrap();
    }
    let _ = t_dir;
}

fn main() {
    #[cfg(unix)]
    hostfxr_helper::run_if_asked();
    let a: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let run = move || match a[0].to_str().unwrap() {
        "members" => for p in &a[1..] {
            let bytes = std::fs::read(p).unwrap();
            let view = borzoi_assembly::Ecma335Assembly::parse(&bytes).unwrap();
            let (defs, _) = borzoi_assembly::EcmaView::enumerate_type_defs_with_skips(&view).unwrap();
            fn go(e: &borzoi_assembly::Entity, d: usize) {
                let pl = |r: Option<&FsharpSourceRange>| r.map_or("NO PLACE".into(), |r| format!("{}:{}:{}", r.file.rsplit('/').next().unwrap(), r.start_line, r.start_column));
                println!("{:d$}{:?} {} (source {:?}) {}", "", e.kind, e.name, e.source_name, pl(e.definition_range.as_ref()));
                if let UnionCases::Known(c) = &e.union_cases { println!("{:d$}  cases {:?}", "", c.iter().map(|c| &c.name).collect::<Vec<_>>()); }
                for m in &e.members { match m {
                    Member::Method(m) => println!("{:d$}  method {} (source {:?}) {} {:?}", "", m.name, m.source_name, pl(m.definition_range.as_deref()), m.val_facts),
                    Member::Property(m) => println!("{:d$}  property {}", "", m.name),
                    Member::Field(m) => println!("{:d$}  field {}", "", m.name),
                    Member::Event(m) => println!("{:d$}  event {}", "", m.name),
                } }
                for n in &e.nested_types { go(n, d + 4); }
            }
            for e in &defs { go(e, 0); }
        },
        "dll" => for p in &a[1..] {
            let bytes = std::fs::read(p).unwrap();
            let r0 = rss().0;
            let t = Instant::now();
            let view = borzoi_assembly::Ecma335Assembly::parse(&bytes).unwrap();
            let (defs, _) = borzoi_assembly::EcmaView::enumerate_type_defs_with_skips(&view).unwrap();
            println!("{}: {} MB file, {} top-level types, {:.0} ms, rss +{} MB", p.file_name().unwrap().to_string_lossy(), bytes.len() / 1_000_000, defs.len(), t.elapsed().as_secs_f64() * 1000.0, rss().0 - r0);
            drop(view);
            println!("   the types alone keep about {} MB", rss().0.saturating_sub(r0));
        },
        "why" => for p in &a[1..] {
            let mut ws = workspace_with(props(), helper());
            let Some(q) = ws.project(p).cloned() else { println!("## {} NOT EVALUATED", p.display()); let mut sem = corpus_semantic_state(); let docs = borzoi::vfs::Vfs::new(); let id = ProjectId::new(p); println!("{}", sem.resolved_project_and_env_for(p, &mut ws, &docs).is_some()); println!("{:?}", sem.fold_outcome(&id, ws.evaluation_id(&id))); continue; };
            println!("## {}\n items {} uncertain {} refs {:?}\n define causes {:?}", p.display(), q.items.len(), q.items_uncertain, q.project_references(), q.define_constants());
            for c in q.compile_condition_uncertainties.iter().take(12) { println!("   compile {c:?}"); }
            for c in q.diagnostics.iter().filter(|d| format!("{d:?}").contains("Uncertain") || format!("{d:?}").contains("Unsupported")).take(25) { let c = format!("{c:?}"); println!("   diag {}", &c[..c.len().min(500)]); }
        },
        "measure" => measure(&a[1], &a[2]),
        "names" => names(&a[1], &a[2], &a[3..]),
        "fcs" => fcs(&a[1], &a[2], &a[3..]),
        m => panic!("no mode {m}"),
    };
    std::thread::Builder::new().stack_size(borzoi::server::SERVER_STACK_BYTES).spawn(run).unwrap().join().unwrap();
}

/// The target's outside surface, and in each dependent the words our own
/// analysis settles and those it doesn't.
fn names(out: &Path, target: &Path, dependents: &[PathBuf]) {
    use std::io::Write;
    let target_asm = std::env::var("XPROJ_ASM").unwrap_or_else(|_| target.file_stem().unwrap().to_string_lossy().into_owned());
    let mut tsv = std::io::BufWriter::new(std::fs::File::create(out).unwrap());
    let mut done = false;
    let mut ws = workspace_with(props(), helper());
    let mut sem = corpus_semantic_state();
    let docs = borzoi::vfs::Vfs::new();
    for p in dependents {
        let inf = sem.inferred_prefix_for(p, usize::MAX, &mut ws, &docs).unwrap();
        let env = Arc::clone(inf.prefix().env());
        if !done {
            done = true;
            for h in env.all_handles().collect::<Vec<_>>() {
                let e = env.entity(h);
                if e.assembly.name != target_asm { continue; }
                let name = e.source_name.clone().unwrap_or(e.name.clone());
                let place = |r: Option<&FsharpSourceRange>| r.map_or("-".into(), |r| format!("{}:{}:{}", r.file, r.start_line, r.start_column));
                writeln!(tsv, "S\t{:?}\t{name}\t{:?}\t{}", e.kind, e.access, place(e.definition_range.as_ref())).unwrap();
                if let UnionCases::Known(cs) = &e.union_cases { for c in cs { writeln!(tsv, "S\tCase\t{}\t{:?}\t{}", c.name, e.access, place(e.definition_range.as_ref())).unwrap(); } }
                for m in &e.members {
                    match m {
                        Member::Method(m) => writeln!(tsv, "S\tMethod/{:?}{}\t{}\t{:?}\t{}", e.kind, if m.is_constructor { "/ctor" } else { "" }, m.source_name.clone().unwrap_or(m.name.clone()), m.access, place(m.definition_range.as_deref())).unwrap(),
                        Member::Property(q) => writeln!(tsv, "S\tProperty/{:?}\t{}\t-\t-", e.kind, q.name).unwrap(),
                        Member::Field(q) => writeln!(tsv, "S\tField/{:?}\t{}\t-\t-", e.kind, q.name).unwrap(),
                        Member::Event(q) => writeln!(tsv, "S\tEvent/{:?}\t{}\t-\t-", e.kind, q.name).unwrap(),
                    }
                }
            }
        }
        let mut open: BTreeMap<String, usize> = BTreeMap::new();
        for f in 0..inf.prefix().resolved().len() {
            let file = &inf.prefix().parses().files()[f];
            let text = &inf.prefix().parses().texts()[f];
            let Some(tree) = file.file.as_impl() else {
                for w in text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '\'')).filter(|w| !w.is_empty()) { *open.entry(w.into()).or_default() += 1; }
                continue;
            };
            let settled: HashSet<usize> = served_records(inf.prefix().resolved().file(f), inf.inference().file(f), text).into_iter().filter(|(_, r)| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved)).map(|(r, _)| usize::from(r.end())).collect();
            use borzoi_cst::syntax::AstNode as _;
            for tok in tree.syntax().descendants_with_tokens().filter_map(|t| t.into_token()) {
                if tok.kind() != borzoi_cst::syntax::SyntaxKind::IDENT_TOK { continue; }
                if settled.contains(&usize::from(tok.text_range().end())) { continue; }
                *open.entry(tok.text().trim_matches('`').to_string()).or_default() += 1;
            }
        }
        for (w, n) in open { writeln!(tsv, "U\t{}\t{w}\t{n}\t-", p.file_stem().unwrap().to_string_lossy()).unwrap(); }
    }
}
