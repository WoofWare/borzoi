//! `borzoi-name-env projects A.fsproj ...`: measure the replay beside `main`.
//! `borzoi-name-env random`: grade the study's random projects, one JSON
//! request a line. `NAME_ENV_FAULT` puts a fault in the replay.

use borzoi::sdk_discovery::HostfxrHelper;
use borzoi_cst::syntax::AstNode as _;
use borzoi_corpus_diff::*;
use borzoi_name_env::env::Env;
use borzoi_name_env::grade::{Grader, Index, Verdict};
use borzoi_name_env::read::Item;
use borzoi_name_env::tables::{self, Names, RawTables, Tally};
use borzoi_name_env::tree::{Ctx, Fault, LibInput};
use borzoi_name_env::walk::{Outcome, Pos, Walk};
use borzoi_name_env::*;
use borzoi_oracle_harness::fcs_position::LineIndex;
use borzoi_sema::{AssemblyEnv, ProjectFile, SourceFile, SyntaxRecovery};
use borzoi_verdict::Lookup;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Arc;

#[cfg(unix)]
#[path = "../../lsp/src/hostfxr_helper.rs"]
mod hostfxr_helper;

/// The faults by name: each `f("...")` in the source, and one that is made here.
fn all_faults() -> Vec<Fault> {
    let mut out = vec![COMMAND_LINE_ORDER];
    for text in [include_str!("tree.rs"), include_str!("env.rs"), include_str!("read.rs"), include_str!("walk.rs")] {
        for (i, _) in text.match_indices(".f(\"") {
            let name = text[i + 4..].split('"').next().expect("a name");
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}
const COMMAND_LINE_ORDER: Fault = "import: in the order of the command line";
fn fault() -> Fault {
    let want = std::env::var("NAME_ENV_FAULT").unwrap_or_default();
    if want.is_empty() {
        return "";
    }
    all_faults().into_iter().find(|f| *f == want).unwrap_or_else(|| panic!("no fault {want:?}"))
}
/// The libraries in the order that the fault gives them.
fn ordered(libs: &[LibInput], refs: &[PathBuf], fault: Fault) -> Vec<LibInput> {
    let mut libs = libs.to_vec();
    if fault == COMMAND_LINE_ORDER {
        libs.sort_by_key(|l| refs.iter().position(|r| *r == l.path));
    }
    libs
}

struct Oracle {
    child: Child,
    out: BufReader<std::process::ChildStdout>,
}
impl Oracle {
    #[allow(clippy::disallowed_methods)]
    fn new() -> Oracle {
        let mut c = fcs_dump_command("name-env-batch").expect("fcs-dump builds");
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("fcs-dump starts");
        let out = BufReader::new(child.stdout.take().expect("piped"));
        Oracle { child, out }
    }
    fn ask(&mut self, v: &Value) -> Result<Value, String> {
        writeln!(self.child.stdin.as_mut().expect("piped"), "{v}").map_err(|e| e.to_string())?;
        let mut line = String::new();
        self.out.read_line(&mut line).map_err(|e| e.to_string())?;
        // A child that has died says nothing: a failure, and not an answer.
        let v: Value = serde_json::from_str(&line).map_err(|e| format!("the oracle said {line:.200?}: {e}"))?;
        match v.get("BatchError") {
            Some(e) => Err(e.to_string()),
            None if v.get("Project").is_none() => Err("the oracle gave no project".into()),
            None => Ok(v),
        }
    }
}
impl Drop for Oracle {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

#[derive(Deserialize)]
struct RawEnv {
    #[serde(rename = "File")]
    file: String,
    #[serde(rename = "Range")]
    range: FcsRange,
    #[serde(rename = "Tables")]
    tables: RawTables,
}
struct Sample {

    file: u32,
    start: u32,
    end: u32,
    tables: RawTables,
    done: std::cell::Cell<bool>,
}
fn samples(v: &Value, paths: &[PathBuf], lines: &[LineIndex<'_>]) -> (Vec<Sample>, Vec<String>) {
    let envs: Vec<RawEnv> = serde_json::from_value(v["Env"]["Envs"].clone()).expect("the tables parse");
    let pool: Vec<String> = serde_json::from_value(v["Env"]["Strings"].clone()).expect("the pool parses");
    let of: HashMap<PathBuf, u32> = paths.iter().enumerate().map(|(i, p)| (path_key(p), i as u32)).collect();
    let l = envs.into_iter().map(|e| {
        let file = of[&path_key(Path::new(&e.file))];
        let ix = &lines[file as usize];
        Sample {
            file,
            start: ix.offset(e.range.start.line, e.range.start.col) as u32,
            end: ix.offset(e.range.end.line, e.range.end.col) as u32,
            tables: e.tables,
            done: false.into(),
        }
    });
    (l.collect(), pool)
}

fn main() {
    #[cfg(unix)]
    hostfxr_helper::run_if_asked();
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).cloned().unwrap_or_default();
    let rest: Vec<String> = args[2.min(args.len())..].to_vec();
    let run = move || match mode.as_str() {
        "projects" => projects(&rest),
        "hidden" => hidden(&rest),
        "random" => random(),
        "faults" => faults(&rest),
        "syntax" => println!("{:#?}", borzoi_cst::parser::parse(&std::fs::read_to_string(&rest[0]).expect("read")).root),
        "perf" => perf(&rest),
        _ => panic!("projects, random or perf"),
    };
    std::thread::Builder::new().stack_size(1 << 30).spawn(run).expect("a thread").join().expect("the run ends");
}

fn load(p: &str) -> LoadedProject {
    let options = LoadOptions {
        hostfxr_helper: HostfxrHelper::at(std::env::current_exe().expect("this binary has a path")),
        ..LoadOptions::default()
    };
    match load_lsp_project_with_options(Path::new(p), &options) {
        Ok(l) => l,
        Err(e) => panic!("{p}: {e}"),
    }
}
fn assembly_name(p: &Path) -> String {
    p.file_stem().expect("a name").to_string_lossy().into_owned()
}

/// F#'s answer for a project: its uses, imports and tables. Kept on disk where
/// `NAME_ENV_CACHE` says.
fn ask_fsharp(p: &str, loaded: &LoadedProject) -> (Value, Vec<FileUses>) {
    let cache = std::env::var_os("NAME_ENV_CACHE").map(PathBuf::from);
    let sample: usize = std::env::var("NAME_ENV_SAMPLE").ok().map_or(6, |s| s.parse().expect("a number"));
    let paths = loaded.parses.paths();
    let request = json!({
        "paths": paths, "refs": loaded.fcs_extra_refs, "defines": loaded.define_constants,
        "langversion": loaded.lang_version, "exclusiveRefs": true, "inputsMayChange": true, "sample": sample, "profile": format!("{},{}", order::profile(&loaded.fcs_extra_refs), assembly_name(Path::new(p))),
    });
    let kept = cache.as_ref().map(|c| c.join(format!("{}-{sample}.json", assembly_name(Path::new(p)))));
    let answer = match kept.as_ref().and_then(|k| std::fs::read_to_string(k).ok()) {
        Some(s) => serde_json::from_str(&s).expect("a kept answer parses"),
        None => {
            let v = Oracle::new().ask(&request).unwrap_or_else(|e| panic!("{p}: {e}"));
            if let Some(k) = &kept {
                std::fs::write(k, v.to_string()).expect("kept");
            }
            v
        }
    };
    let sources: Vec<(PathBuf, Arc<str>)> = paths.iter().cloned().zip(loaded.parses.texts().iter().cloned()).collect();
    let fcs = parse_project_uses(&answer["Project"].to_string(), &sources).expect("the uses parse");
    for d in fcs.iter().flat_map(|f| f.error_diagnostics().chain(f.errors_in_no_file())).take(5) {
        eprintln!("F# says: {d:?}");
    }
    let errors: usize = fcs.iter().map(|f| f.error_diagnostics().count() + f.errors_in_no_file().count()).sum();
    assert_eq!(errors, 0, "{p}: F# reports errors, so nothing is compared");
    assert!(fcs.iter().map(|f| f.uses.len()).sum::<usize>() > 0, "{p}: F# reports no use");
    (answer, fcs)
}

fn projects(list: &[String]) {
    let mut all = Report::default();
    for p in list {
        let loaded = load(p);
        let (answer, fcs) = ask_fsharp(p, &loaded);
        let given = Given::new(p, &loaded, answer, fcs);
        let r = given.measure(&loaded, true, fault());
        println!("==== {p}");
        r.print(false);
        all.absorb(r);
    }
    println!("==== all {} projects", list.len());
    all.print(true);
    if let Some(out) = std::env::var_os("NAME_ENV_OUT") {
        std::fs::write(out, serde_json::to_string_pretty(&all.json()).expect("json")).expect("written");
    }
}

/// The same uses again, with references that can't be read: each is a file
/// of rubbish to the reader, as a damaged DLL is to the server. F#'s answers
/// are still those with every reference.
fn hidden(list: &[String]) {
    let mut out = Vec::new();
    for p in list {
        let full = load(p);
        let (answer, fcs) = ask_fsharp(p, &full);
        let refs = &full.fcs_extra_refs;
        let framework = |r: &PathBuf| {
            let r = r.to_string_lossy().to_lowercase();
            r.contains("microsoft.netcore.app.ref") || r.contains("netstandard.library") || r.contains("/packs/")
        };
        let packages: Vec<PathBuf> = refs.iter().filter(|r| !framework(r)).cloned().collect();
        let one = if order::profile(refs) == "netstandard" { "netstandard" } else { "System.Collections" };
        let mut variants: Vec<(String, Vec<PathBuf>)> = vec![("nothing".into(), Vec::new())];
        variants.extend(packages.iter().map(|r| (assembly_name(r), vec![r.clone()])));
        variants.push((format!("{one} (framework)"), refs.iter().filter(|r| assembly_name(r) == one).cloned().collect()));
        variants.push(("every package".into(), packages.clone()));
        let junk = std::env::temp_dir().join(format!("name-env-junk-{}", std::process::id()));
        std::fs::create_dir_all(&junk).expect("made");
        for (what, gone) in variants {
            assert!(what == "nothing" || !gone.is_empty(), "{p}: nothing is hidden for {what}");
            let read: Vec<PathBuf> = refs.iter().map(|r| {
                if !gone.contains(r) {
                    return r.clone();
                }
                let j = junk.join(r.file_name().expect("a name"));
                std::fs::write(&j, b"MZ, and then nothing that can be read").expect("written");
                j
            }).collect();
            let env = environment(&read);
            assert_eq!(env.identities_incomplete(), !gone.is_empty(), "{p}: {what}");
            let mut part = full.clone();
            part.resolved = Arc::new(borzoi_sema::resolve_project_files(full.parses.files(), &env));
            part.assembly_env = Arc::new(env);
            let given = Given::new(p, &part, answer.clone(), fcs.clone());
            let r = given.measure(&part, false, "");
            let mut c: BTreeMap<String, usize> = BTreeMap::new();
            for ((m, v), n) in r.cells.values().flatten() {
                *c.entry(format!("{m} / {v}")).or_default() += n;
            }
            println!("{} | hidden: {what} | {c:?}", assembly_name(Path::new(p)));
            for w in r.wrong.iter().chain(&r.main_wrong).take(40) {
                println!("    {w}");
            }
            out.push(json!({"project": assembly_name(Path::new(p)), "hidden": what, "counts": c, "wrong": r.wrong, "main wrong": r.main_wrong, "lost": r.lost_examples, "causes": r.causes.iter().map(|((c, d), n)| json!([c, d, n])).collect::<Vec<_>>()}));
        }
        let _ = std::fs::remove_dir_all(&junk);
    }
    if let Some(o) = std::env::var_os("NAME_ENV_OUT") {
        std::fs::write(o, serde_json::to_string_pretty(&json!(out)).expect("json")).expect("written");
    }
}

/// A project with F#'s answers and `main`'s, ready to be replayed.
struct Given {
    path: String,
    imports: Vec<PathBuf>,
    fcs: Vec<FileUses>,
    main: Comparison,
    libs: Vec<LibInput>,
    wanted: Vec<Sample>,
    pool: Vec<String>,
}
impl Given {
    fn new(p: &str, loaded: &LoadedProject, answer: Value, fcs: Vec<FileUses>) -> Given {
        let lines: Vec<LineIndex<'_>> = loaded.parses.texts().iter().map(|t| LineIndex::new(t)).collect();
        let (wanted, pool) = samples(&answer, loaded.parses.paths(), &lines);
        Given {
            path: p.to_owned(),
            imports: answer["Env"]["Imports"].as_array().expect("imports").iter().filter_map(|i| i["File"].as_str().map(PathBuf::from)).collect(),
            main: compare_project_uses(loaded, &fcs),
            fcs,
            libs: libraries(&loaded.assembly_env, &loaded.fcs_extra_refs, &assembly_name(Path::new(p))),
            wanted,
            pool,
        }
    }
    fn measure(&self, loaded: &LoadedProject, with_tables: bool, fault: Fault) -> Report {
    let Given { path: p, imports, fcs, main, libs, wanted, pool } = self;
    let paths = loaded.parses.paths();
    let texts = loaded.parses.texts();
    let mine = order::import_order(&loaded.fcs_extra_refs);
    let same = imports.iter().map(|p| path_key(p)).eq(mine.iter().map(|p| path_key(p)));
    let mut r = Report::default();
    r.projects.push(json!({"project": p, "files": paths.len(), "references": imports.len(), "import order as F#'s": same}));
    if !same {
        let first = imports.iter().zip(&mine).position(|(a, b)| path_key(a) != path_key(b));
        eprintln!("{p}: IMPORT ORDER DIFFERS at {first:?}: F# {} of them, here {}; {:?} / {:?}", imports.len(), mine.len(),
            first.map(|i| &imports[i]), first.map(|i| &mine[i]));
    }

    if let Ok(want) = std::env::var("NAME_ENV_DUMP") {
        let asm = &loaded.assembly_env;
        for h in asm.all_handles() {
            let e = asm.entity(h);
            if want.split(',').any(|w| w == e.name) {
                println!("{} {} {:?} {:?} auto {} rqa {} source {:?} attrs {:?} members {} range {:?}", e.assembly.name, asm.entity_full_name(h), e.kind, e.access, e.is_auto_open, e.is_require_qualified_access, e.source_name,
                    e.custom_attrs.iter().map(|a| format!("{:?}", a.attribute_type)).collect::<Vec<_>>().len(), e.members.len(), e.definition_range);
            }
        }
    }
    let ctx = Ctx::new(&loaded.assembly_env, ordered(libs, &loaded.fcs_extra_refs, fault), fault);
    let lines: Vec<LineIndex<'_>> = texts.iter().map(|t| LineIndex::new(t)).collect();
    wanted.iter().for_each(|s| s.done.set(false));
    let mut walk = Walk::new(Env::new(&ctx));
    custom_operations(&ctx, &loaded.parses.files().iter().map(|f| f.file.syntax()).collect::<Vec<_>>(), &mut walk);
    let (uses, tally) = replay(&ctx, &mut walk, paths, loaded.parses.files(), if with_tables { wanted } else { &[] }, pool, &lines, None);
    r.tally = tally;
    r.samples = wanted.len();
    r.samples_met = wanted.iter().filter(|s| s.done.get()).count();

    let grader = Grader { ctx: &ctx, asm: &loaded.assembly_env, files: paths.iter().enumerate().map(|(i, p)| (path_key(p), i as u32)).collect() };
    let mut ledger: HashMap<(PathBuf, (usize, usize), String), VecDeque<ItemOutcome>> = HashMap::default();
    for l in &main.ledger {
        if !matches!(l.outcome, ItemOutcome::UnmodelledBinder(_) | ItemOutcome::UnoracledDefinition | ItemOutcome::UnoracledOrPatternAlias | ItemOutcome::ReverseDivergence) {
            ledger.entry((l.file.clone(), l.range, l.name.clone())).or_default().push_back(l.outcome.clone());
        }
    }
    for f in fcs {
        let i = grader.files[&path_key(&f.path)] as usize;
        let index = Index::new(&uses[i]);
        let mut graded: HashSet<(usize, usize)> = HashSet::default();
        for u in &f.uses {
            graded.insert((u.start, u.end));
            let outcome = ledger.get_mut(&(paths[i].clone(), (u.start, u.end), u.name.clone())).and_then(|l| l.pop_front()).expect("main graded each use");
            let main = match outcome {
                ItemOutcome::Match(_, AnswerSurface::Member) => "right, by inference",
                ItemOutcome::Match(..) => "right",
                ItemOutcome::Deferral { .. } => "declined",
                ItemOutcome::Divergence(_) => "WRONG",
                _ => continue,
            };
            let at = index.at(u.start, u.end);
            let v = at.map_or(Verdict::NotAPath, |(w, i)| grader.grade(w, i, u));
            let (pos, names) = match at {
                Some((w, k)) => (format!("{:?}", w.pos), if k + 1 < w.segs.len() { "a qualifier".to_owned() } else { format!("last of {}", w.segs.len()) }),
                None => (format!("no path: {}", u.symbol_kind.as_deref().unwrap_or("?")), String::new()),
            };
            let say = |what: &str| {
                let (l, c) = lines[i].position(u.start);
                let text = &texts[i][u.start..u.end];
                format!("{}:{l}:{c} `{text}` ({pos}) F#: {} {:?} {:?}; {what}", paths[i].file_name().expect("a name").to_string_lossy(), u.symbol_kind.as_deref().unwrap_or("?"),
                    u.full_name.as_deref().unwrap_or(&u.name), match &u.decl { UseDecl::InProject(d) => format!("{}:{}", d.file.file_name().expect("a name").to_string_lossy(), d.start), _ => u.assembly.clone().unwrap_or_default() })
            };
            r.count(&pos, &names, main, &v, say);
        }
        // What the replay names and F# doesn't record.
        for w in &uses[i] {
            let Outcome::Path(Lookup::Found(a)) = &w.outcome else { continue };
            if matches!(a.item, Item::New) {
                continue;
            }
            let end = usize::from(w.segs[a.used - 1].1.end());
            if !f.uses.iter().any(|u| u.end == end) {
                let (l, c) = lines[i].position(w.segs[0].1.start().into());
                let text: Vec<_> = w.segs.iter().map(|s| ctx.syms.text(s.0).to_string()).collect();
                r.silent(w.pos, || format!("{}:{l}:{c} {}", paths[i].file_name().expect("a name").to_string_lossy(), text.join(".")));
            }
        }
    }
    r
    }
}

#[allow(clippy::too_many_arguments)]
fn replay<'a>(
    ctx: &Ctx<'a>,
    walk: &mut Walk<'_, '_, 'a>,
    paths: &[PathBuf],
    files: &[ProjectFile],
    wanted: &[Sample],
    pool: &[String],
    lines: &[LineIndex<'_>],
    only: Option<&borzoi_sema::hash::HashSet<String>>,
) -> (Vec<Vec<walk::Use>>, Tally) {
    let tally = std::rc::Rc::new(std::cell::RefCell::new(Tally::default()));
    let texts: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
    let mut out = Vec::new();
    for (i, (p, f)) in paths.iter().zip(files).enumerate() {
        walk.file = i as u32;
        // The probe borrows what outlives this file's walk only.
        let (t, texts, names_lines) = (tally.clone(), &texts, lines);
        let here: Vec<&Sample> = wanted.iter().filter(|s| s.file == i as u32).collect();
        let probe = move |env: &Env<'_, '_>, pos: Pos, segs: &[(tree::Sym, borzoi_cst::syntax::TextRange)]| {
            for s in &here {
                let ends = segs.iter().any(|g| u32::from(g.1.end()) == s.end && (u32::from(g.1.start()) == s.start || u32::from(segs[0].1.start()) == s.start));
                if ends && !s.done.replace(true) {
                    let names = Names { ctx: env.ctx, paths: texts, lines: names_lines };
                    let (l, c) = names_lines[i].position(s.start as usize);
                    let at = format!("{}:{l}:{c}", texts[i].rsplit('/').next().unwrap_or(""));
                    tables::compare(env, &names, &s.tables, pool, only, &at, !matches!(pos, Pos::Expr | Pos::Pattern | Pos::Label), &mut t.borrow_mut());
                }
            }
        };
        // Safety: the probe is taken off again before anything it borrows goes.
        let probe: walk::Probe<'_> = Box::new(probe);
        walk.probe = Some(unsafe { std::mem::transmute::<walk::Probe<'_>, walk::Probe<'_>>(probe) });
        walk_file(walk, p, f);
        walk.probe = None;
        out.push(std::mem::take(&mut walk.uses));
    }
    let _ = ctx;
    let t = std::mem::take(&mut *tally.borrow_mut());
    (out, t)
}

type Cell = BTreeMap<(&'static str, String), usize>;
#[derive(Default)]
struct Report {
    projects: Vec<Value>,
    /// (position, names) -> (main, replay) -> uses.
    cells: BTreeMap<(String, String), Cell>,
    causes: BTreeMap<(String, String), usize>,
    lost: BTreeMap<String, usize>,
    wrong: Vec<String>,
    main_wrong: Vec<String>,
    /// Right here, and declined by `main`.
    gained: Vec<String>,
    /// What no path of the walk ends at.
    pathless: Vec<String>,
    lost_examples: Vec<String>,
    declined_examples: BTreeMap<String, Vec<String>>,
    silent: BTreeMap<String, (usize, Vec<String>)>,
    tally: Tally,
    samples: usize,
    samples_met: usize,
}
impl Report {
    fn count(&mut self, pos: &str, names: &str, main: &'static str, v: &Verdict, say: impl Fn(&str) -> String) {
        let replay = match v {
            Verdict::Right => "right",
            Verdict::Group => "right type, a group of members",
            Verdict::Beyond => "past a value",
            Verdict::Declined(..) => "declined",
            Verdict::Wrong(_) => "WRONG",
            Verdict::NotAPath => "no path",
        };
        *self.cells.entry((pos.into(), names.into())).or_default().entry((main, replay.into())).or_default() += 1;
        if main == "declined" && *v == Verdict::Right {
            self.gained.push(say("gained"));
        }
        if *v == Verdict::NotAPath {
            self.pathless.push(say(main));
        }
        if main == "WRONG" {
            self.main_wrong.push(say(&format!("main is wrong; replay: {replay}")));
        }
        match v {
            Verdict::Declined(c, d) => {
                *self.causes.entry((format!("{c:?}"), d.clone())).or_default() += 1;
                if main == "right" {
                    *self.lost.entry(format!("declined: {c:?}")).or_default() += 1;
                    self.lost_examples.push(say(&format!("replay: {c:?} {d}")));
                }
                let l = self.declined_examples.entry(format!("{c:?}")).or_default();
                if l.len() < 12 {
                    l.push(say(d));
                }
            }
            Verdict::Wrong(w) => {
                if main == "right" {
                    *self.lost.entry("WRONG".into()).or_default() += 1;
                }
                self.wrong.push(say(&format!("replay: {w}; main: {main}")));
            }
            Verdict::NotAPath | Verdict::Beyond | Verdict::Group if main == "right" => {
                *self.lost.entry(format!("({replay})")).or_default() += 1;
                self.lost_examples.push(say(&format!("replay: {replay}")));
            }
            _ => {}
        }
    }
    fn silent(&mut self, pos: Pos, say: impl Fn() -> String) {
        let e = self.silent.entry(format!("{pos:?}")).or_default();
        e.0 += 1;
        if e.1.len() < 15 {
            e.1.push(say());
        }
    }
    fn absorb(&mut self, o: Report) {
        self.projects.extend(o.projects);
        for (k, c) in o.cells {
            let t = self.cells.entry(k).or_default();
            for (k, n) in c {
                *t.entry(k).or_default() += n;
            }
        }
        for (k, n) in o.causes {
            *self.causes.entry(k).or_default() += n;
        }
        for (k, n) in o.lost {
            *self.lost.entry(k).or_default() += n;
        }
        self.wrong.extend(o.wrong);
        self.main_wrong.extend(o.main_wrong);
        self.gained.extend(o.gained);
        self.pathless.extend(o.pathless);
        self.lost_examples.extend(o.lost_examples);
        for (k, l) in o.declined_examples {
            self.declined_examples.entry(k).or_default().extend(l);
        }
        for (k, (n, l)) in o.silent {
            let e = self.silent.entry(k).or_default();
            e.0 += n;
            e.1.extend(l);
        }
        for (k, n) in o.tally.keys {
            *self.tally.keys.entry(k).or_default() += n;
        }
        for (k, l) in o.tally.examples {
            for (e, (n, at)) in l {
                let t = self.tally.examples.entry(k.clone()).or_default().entry(e).or_default();
                t.0 += n;
                t.1 = at;
            }
        }
        self.tally.environments += o.tally.environments;
        self.samples += o.samples;
        self.samples_met += o.samples_met;
    }
    fn json(&self) -> Value {
        json!({
            "projects": self.projects,
            "cells": self.cells.iter().map(|((p, n), c)| json!({"position": p, "names": n, "counts": c.iter().map(|((m, r), k)| json!([m, r, k])).collect::<Vec<_>>()})).collect::<Vec<_>>(),
            "causes": self.causes.iter().map(|((c, d), n)| json!([c, d, n])).collect::<Vec<_>>(),
            "lost": self.lost, "gained": self.gained, "pathless": self.pathless, "wrong": self.wrong, "main wrong": self.main_wrong, "lost examples": self.lost_examples, "declined examples": self.declined_examples,
            "silent": self.silent,
            "tables": self.tally.keys.iter().map(|((t, v), n)| json!([t, v, n])).collect::<Vec<_>>(),
            "table examples": self.tally.examples.iter().map(|((t, v), l)| json!([t, v, l])).collect::<Vec<_>>(),
            "environments": self.tally.environments, "samples": self.samples, "samples met": self.samples_met,
        })
    }
    fn print(&self, full: bool) {
        for p in &self.projects {
            println!("  {p}");
        }
        let mut total: Cell = Cell::new();
        for ((p, n), c) in &self.cells {
            if full {
                println!("  {p:28} {n:14} {}", show(c));
            }
            for (k, n) in c {
                *total.entry(k.clone()).or_default() += n;
            }
        }
        println!("  all: {}", show(&total));
        println!("  right today and not by the replay: {:?}", self.lost);
        let mut causes: BTreeMap<&str, usize> = BTreeMap::new();
        for ((c, _), n) in &self.causes {
            *causes.entry(c).or_default() += n;
        }
        println!("  declines by cause: {causes:?}");
        println!("  wrong: {}", self.wrong.len());
        for w in self.wrong.iter().take(if full { 0 } else { 25 }) {
            println!("    {w}");
        }
        println!("  named by the replay, and not recorded by F#: {:?}", self.silent.iter().map(|(k, v)| (k, v.0)).collect::<Vec<_>>());
        println!("  tables at {} of {} sampled uses: {:?}", self.tally.environments, self.samples, self.tally.keys);
        for ((t, v), l) in &self.tally.examples {
            if !v.starts_with("under a mark") && !v.starts_with("equal") {
                for e in l.keys().take(if full { 0 } else { 4 }) {
                    println!("    {t} {v}: {e:.600}");
                }
            }
        }
    }
}
fn show(c: &Cell) -> String {
    c.iter().map(|((m, r), n)| format!("[{m} / {r}] {n}")).collect::<Vec<_>>().join("  ")
}

// ---- random projects ----------------------------------------------------------

#[derive(Deserialize)]
struct Request {
    id: Value,
    files: Vec<RequestFile>,
    #[serde(default)]
    refs: Vec<PathBuf>,
    /// The lines of probes, and of `open`s, whose errors are part of the test.
    probes: Vec<(String, u32)>,
    opens: Vec<(String, u32)>,
    /// Lines on which an error abandons a whole group.
    strict: Vec<(String, u32)>,
    #[serde(default)]
    names: Vec<String>,
    #[serde(default)]
    sample: usize,
}
#[derive(Deserialize)]
struct RequestFile {
    name: String,
    text: String,
}

fn environment(refs: &[PathBuf]) -> AssemblyEnv {
    let observer = borzoi::observed::Unobserved::Harness.dated_observer();
    borzoi::semantic::build_env_from_dll_paths(refs.iter().map(|p| p.as_path()), borzoi::semantic::DllCache::Unused, &observer).0
}
/// A random project that F# accepts, with F#'s answers.
struct Case {
    q: Request,
    paths: Vec<PathBuf>,
    texts: Vec<Arc<str>>,
    files: Vec<ProjectFile>,
    refs: Vec<PathBuf>,
    fcs: Vec<FileUses>,
    wanted: Vec<Sample>,
    pool: Vec<String>,
    /// Its own environment, where it has references of its own.
    asm: Option<AssemblyEnv>,
    libs: Vec<LibInput>,
}
fn on(l: &[(String, u32)], f: &Path, line: u32) -> bool {
    l.iter().any(|(n, k)| f.ends_with(n) && *k == line)
}
impl Case {
    fn new(q: Request, here: &Path, base: &[PathBuf], base_env: &AssemblyEnv, oracle: &mut Option<Oracle>) -> Result<Case, i32> {
        use std::hash::{DefaultHasher, Hash as _, Hasher as _};
        let paths: Vec<PathBuf> = q.files.iter().map(|f| here.join(&f.name)).collect();
        let refs: Vec<PathBuf> = base.iter().chain(&q.refs).cloned().collect();
        let ask = json!({
            "paths": paths, "refs": refs, "exclusiveRefs": true, "sample": q.sample, "names": q.names, "inputsMayChange": false, "profile": "netcore",
        });
        // The key is all that the answer depends on.
        let mut h = DefaultHasher::new();
        ask.to_string().hash(&mut h);
        q.files.iter().for_each(|f| f.text.hash(&mut h));
        q.refs.iter().for_each(|r| std::fs::read(r).expect("a reference").hash(&mut h));
        let kept = std::env::var_os("NAME_ENV_CACHE").map(|c| PathBuf::from(c).join("random").join(format!("{:016x}.json", h.finish())));
        let answer: Value = match kept.as_ref().and_then(|k| std::fs::read_to_string(k).ok()) {
            Some(s) => serde_json::from_str(&s).expect("a kept answer parses"),
            None => {
                std::fs::create_dir_all(here).expect("made");
                for (p, f) in paths.iter().zip(&q.files) {
                    std::fs::write(p, &f.text).expect("written");
                }
                let v = oracle.get_or_insert_with(Oracle::new).ask(&ask).unwrap_or_else(|e| panic!("project {}: {e}", q.id));
                let _ = std::fs::remove_dir_all(here);
                if let Some(k) = kept {
                    std::fs::create_dir_all(k.parent().expect("a directory")).expect("made");
                    std::fs::write(k, v.to_string()).expect("kept");
                }
                v
            }
        };
        let texts: Vec<Arc<str>> = q.files.iter().map(|f| f.text.as_str().into()).collect();
        let sources: Vec<(PathBuf, Arc<str>)> = paths.iter().cloned().zip(texts.iter().cloned()).collect();
        let fcs = parse_project_uses(&answer["Project"].to_string(), &sources).expect("the uses parse");
        let bad = fcs.iter().flat_map(|f| f.error_diagnostics().map(move |d| (f, d)))
            .find(|(f, d)| !(on(&q.probes, &f.path, d.range.start.line) || on(&q.opens, &f.path, d.range.start.line)) || on(&q.strict, &f.path, d.range.start.line));
        if let Some((_, d)) = bad {
            return Err(d.error_number);
        }
        for f in &q.files {
            let p = if f.name.ends_with(".fsi") { borzoi_cst::parser::parse_sig(&f.text) } else { borzoi_cst::parser::parse(&f.text) };
            if !p.errors.is_empty() {
                println!("OUR PARSER REFUSES {} {}", q.id, f.name);
                return Err(-1);
            }
        }
        let parsed: Vec<(SourceFile, SyntaxRecovery)> = q.files.iter().map(|f| {
            if f.name.ends_with(".fsi") {
                let p = borzoi_cst::parser::parse_sig(&f.text);
                assert!(p.errors.is_empty(), "{}: our parser refuses {}", q.id, f.name);
                let r = SyntaxRecovery::of(&p);
                (SourceFile::Sig(borzoi_cst::syntax::SigFile::cast(p.root).expect("a signature")), r)
            } else {
                let p = borzoi_cst::parser::parse(&f.text);
                assert!(p.errors.is_empty(), "{}: our parser refuses {}: {:?}", q.id, f.name, p.errors);
                let r = SyntaxRecovery::of(&p);
                (SourceFile::Impl(borzoi_cst::syntax::ImplFile::cast(p.root).expect("a file")), r)
            }
        }).collect();
        let files: Vec<SourceFile> = parsed.iter().map(|p| p.0.clone()).collect();
        let files: Vec<ProjectFile> = parsed.into_iter().zip(borzoi_sema::qualified_names(&files, &paths)).map(|((f, r), q)| ProjectFile::new(f, q, r)).collect();
        let asm = (!q.refs.is_empty()).then(|| environment(&refs));
        let libs = libraries(asm.as_ref().unwrap_or(base_env), &refs, "fcs-dump-uses-project");
        let lines: Vec<LineIndex<'_>> = texts.iter().map(|t| LineIndex::new(t)).collect();
        let (wanted, pool) = samples(&answer, &paths, &lines);
        Ok(Case { q, paths, files, refs, fcs, wanted, pool, asm, libs, texts: texts.clone() })
    }

    fn grade(&self, base_env: &AssemblyEnv, fault: Fault, n: &mut BTreeMap<String, usize>, tally: &mut Tally, shown: &mut usize) {
        let q = &self.q;
        let asm = self.asm.as_ref().unwrap_or(base_env);
        let ctx = Ctx::new(asm, ordered(&self.libs, &self.refs, fault), fault);
        let lines: Vec<LineIndex<'_>> = self.texts.iter().map(|t| LineIndex::new(t)).collect();
        self.wanted.iter().for_each(|s| s.done.set(false));
        if std::env::var("NAME_ENV_DUMP").is_ok_and(|w| q.id.to_string() == w) {
            for h in asm.all_handles() {
                let e = asm.entity(h);
                if e.assembly.name.starts_with("lib") {
                    println!("{} {} `{} {:?} {:?} source {:?} metadata {:?} auto {} members {:?}", e.assembly.name, asm.entity_full_name(h), e.generic_parameters.len(), e.kind, e.access, e.source_name, e.metadata_name, e.is_auto_open, e.members.len());
                }
            }
        }
        let mut walk = Walk::new(Env::new(&ctx));
        custom_operations(&ctx, &self.files.iter().map(|f| f.file.syntax()).collect::<Vec<_>>(), &mut walk);
        let only: borzoi_sema::hash::HashSet<String> = q.names.iter().cloned().collect();
        let (uses, t) = replay(&ctx, &mut walk, &self.paths, &self.files, &self.wanted, &self.pool, &lines, Some(&only));
        tally.environments += t.environments;
        for (k, v) in t.keys {
            *tally.keys.entry(k).or_default() += v;
        }
        for (k, l) in t.examples {
            let k = (k.0, k.1.clone());
            if !k.1.starts_with("equal") && !k.1.starts_with("under a mark") && tally.examples.entry(k.clone()).or_default().len() < 6 {
                tally.examples.entry(k).or_default().extend(l.into_iter().map(|(e, n)| (format!("project {}: {e}", q.id), n)));
            }
        }
        let grader = Grader { ctx: &ctx, asm, files: self.paths.iter().enumerate().map(|(i, p)| (path_key(p), i as u32)).collect() };
        for f in &self.fcs {
            let i = grader.files[&path_key(&f.path)] as usize;
            for w in &uses[i] {
                let line = lines[i].position(w.segs[0].1.start().into()).0;
                if !on(&q.probes, &f.path, line) || !w.segs.iter().any(|s| q.names.contains(&ctx.syms.text(s.0).to_string())) {
                    continue;
                }
                // What F# records along the path, but for modules and namespaces.
                let used = match &w.outcome {
                    Outcome::Path(Lookup::Found(a)) => a.used,
                    _ => 0,
                };
                let recorded: Vec<(usize, &ProjectUse)> = f.uses.iter().filter(|u| !u.is_from_definition && !u.is_compiler_generated).filter_map(|u| {
                    let k = w.segs.iter().position(|s| usize::from(s.1.end()) == u.end)?;
                    let start = usize::from(w.segs[0].1.start());
                    (u.start == start || u.start == usize::from(w.segs[k].1.start())).then_some((k, u))
                }).collect();
                let real: Vec<&(usize, &ProjectUse)> = recorded.iter().filter(|(_, u)| !matches!(u.symbol_kind.as_deref(), Some("module" | "namespace"))).collect();
                let v: String = match &w.outcome {
                    Outcome::Path(Lookup::Unknown(m)) => format!("declined: {:?}", m.cause),
                    Outcome::Path(Lookup::ProvedAbsent) if real.is_empty() => "nothing, as F#".into(),
                    Outcome::Path(Lookup::Found(a)) if matches!(a.item, Item::New) => if real.is_empty() { "a new name, as F#".into() } else { "WRONG".into() },
                    Outcome::Path(Lookup::Found(_)) => {
                        let last: Vec<Verdict> = recorded.iter().filter(|(k, _)| k + 1 == used).map(|(k, u)| grader.grade(w, *k, u)).collect();
                        // F# records what's on the way to a thing that it then
                        // refuses; that much must agree.
                        let way = real.iter().filter(|(k, _)| k + 1 < used).all(|(k, u)| grader.grade(w, *k, u) == Verdict::Right);
                        if last.iter().any(|v| matches!(v, Verdict::Right | Verdict::Group)) {
                            "right".into()
                        } else if way && !recorded.iter().any(|(k, u)| k + 1 >= used && !matches!(u.symbol_kind.as_deref(), Some("module" | "namespace"))) {
                            "F# is silent".into()
                        } else {
                            "WRONG".into()
                        }
                    }
                    Outcome::Path(Lookup::Found(_) | Lookup::ProvedAbsent) => "WRONG".into(),
                    Outcome::Modules(l, more) => {
                        let last: Vec<Verdict> = recorded.iter().filter(|(k, _)| k + 1 == w.segs.len()).map(|(k, u)| grader.grade(w, *k, u)).collect();
                        match (l.is_empty(), more, last.as_slice()) {
                            (_, Some(m), _) => format!("declined: {:?}", m.cause),
                            (true, None, []) => "nothing, as F#".into(),
                            (false, None, l) if l.contains(&Verdict::Right) => "right".into(),
                            _ => "WRONG".into(),
                        }
                    }
                };
                let wanted_silent = v == "F# is silent" && w.pos != Pos::Pattern && std::env::var_os("NAME_ENV_SILENT").is_some();
                if (v == "WRONG" || wanted_silent) && *shown < 60 {
                    *shown += 1;
                    let path: Vec<_> = w.segs.iter().map(|s| ctx.syms.text(s.0).to_string()).collect();
                    println!("{v}: project {} {}:{line} {:?} {} | replay {:?}", q.id, q.files[i].name, w.pos, path.join("."), match &w.outcome { Outcome::Path(Lookup::Found(a)) => format!("{} using {}", grader.describe(&a.item), a.used), o => format!("{o:?}") });
                    for (k, u) in &recorded {
                        println!("   F# name {k}: {:?} {} {:?} {:?}", u.symbol_kind, u.name, u.decl, assembly_decl(u).map(|d| (d.assembly, d.full_name, d.leaf, d.structural)));
                    }
                }
                *n.entry(format!("{v} [{:?}]", w.pos)).or_default() += 1;
                *n.entry(v).or_default() += 1;
            }
        }
    }
}

fn cases() -> (AssemblyEnv, Vec<Case>, BTreeMap<String, usize>) {
    let base: Vec<PathBuf> = std::env::var("NAME_ENV_REFS").expect("NAME_ENV_REFS: the base references").split(':').map(PathBuf::from).collect();
    let base_env = environment(&base);
    let dir = PathBuf::from(std::env::var("NAME_ENV_TMP").expect("NAME_ENV_TMP: a directory of this run's own"));
    let mut oracle = None;
    let mut n: BTreeMap<String, usize> = BTreeMap::new();
    let mut out = Vec::new();
    for (k, line) in std::io::stdin().lock().lines().enumerate() {
        let q: Request = serde_json::from_str(&line.expect("a line")).expect("a request");
        match Case::new(q, &dir.join(format!("p{k}")), &base, &base_env, &mut oracle) {
            Ok(c) => {
                *n.entry("projects".into()).or_default() += 1;
                out.push(c);
            }
            Err(e) => {
                *n.entry("rejected by F#".into()).or_default() += 1;
                *n.entry(format!("  FS{e:04}")).or_default() += 1;
            }
        }
    }
    assert!(!out.is_empty(), "no project was compared");
    (base_env, out, n)
}
fn random() {
    let (base_env, cases, mut n) = cases();
    let mut tally = Tally::default();
    let mut shown = 0;
    for c in &cases {
        c.grade(&base_env, fault(), &mut n, &mut tally, &mut shown);
    }
    for (k, v) in &n {
        println!("{v:8} {k}");
    }
    println!("tables at {} uses", tally.environments);
    for ((t, v), k) in &tally.keys {
        println!("{k:8} {t} {v}");
    }
    for ((t, v), l) in &tally.examples {
        for e in l.keys().take(4) {
            println!("   {t} {v}: {e:.500}");
        }
    }
}

/// Every fault, one at a time, over the projects named, or over the random
/// ones on the standard input: what each changes.
fn faults(list: &[String]) {
    let only = std::env::var("NAME_ENV_ONLY").unwrap_or_default();
    let faults: Vec<Fault> = std::iter::once("").chain(all_faults().into_iter().filter(|f| f.contains(&*only))).collect();
    let say = |what: &str, f: Fault, wrong: usize, right: usize, tally: &Tally, first: Option<&String>| {
        let keys: Vec<Value> = tally.keys.iter().map(|((t, v), n)| json!([t, v, n])).collect();
        println!("{}", json!({"over": what, "fault": f, "wrong": wrong, "right": right, "tables": keys, "example": first}));
    };
    if list.is_empty() {
        let (base_env, cases, _) = cases();
        for f in faults {
            let (mut n, mut tally, mut shown) = (BTreeMap::new(), Tally::default(), 99);
            for c in &cases {
                c.grade(&base_env, f, &mut n, &mut tally, &mut shown);
            }
            let of = |k: &str| n.get(k).copied().unwrap_or(0);
            say("random", f, of("WRONG"), of("right") + of("nothing, as F#") + of("a new name, as F#"), &tally, None);
        }
        return;
    }
    for p in list {
        let loaded = load(p);
        let (answer, fcs) = ask_fsharp(p, &loaded);
        let mut given = Given::new(p, &loaded, answer, fcs);
        // The tables at 60 of the uses, spread over the project: comparing
        // them is nearly all of the time that a fault takes.
        let step = given.wanted.len().div_ceil(60).max(1);
        given.wanted = given.wanted.into_iter().step_by(step).collect();
        for &f in &faults {
            let r = given.measure(&loaded, true, f);
            let right = r.cells.values().flatten().filter(|((_, v), _)| v == "right").map(|(_, n)| n).sum();
            say(&assembly_name(Path::new(p)), f, r.wrong.len(), right, &r.tally, r.wrong.first());
        }
    }
}

// ---- cost -----------------------------------------------------------------------

/// Counts what is allocated, for the phases of `perf`.
struct Counting;
static ALLOCATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        BYTES.fetch_add(l.size() as u64, std::sync::atomic::Ordering::Relaxed);
        unsafe { std::alloc::System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        unsafe { std::alloc::System.dealloc(p, l) }
    }
}
#[global_allocator]
static COUNTING: Counting = Counting;

/// The phases, each a function by its own name, so that callgrind can count
/// what happens inside it (`--toggle-collect=phase_*`).
mod phase {
    use super::*;
    use borzoi_sema::ResolvedProject;
    macro_rules! phases {
        ($($name:ident($($a:ident: $t:ty),*) -> $r:ty $b:block)*) => {
            $(#[unsafe(no_mangle)] #[inline(never)] pub fn $name<'c, 'a, 'f>($($a: $t),*) -> $r where 'a: 'c { std::hint::black_box(stringify!($name)); $b })*
        };
    }
    phases! {
        phase_today_whole(files: &'c [ProjectFile], asm: &'a AssemblyEnv) -> ResolvedProject { borzoi_sema::resolve_project_files(files, asm) }
        phase_today_again(files: &'c [ProjectFile], asm: &'a AssemblyEnv) -> ResolvedProject { borzoi_sema::resolve_project_files(files, asm) }
        phase_today_comment(old: &'c [ProjectFile], was: &'c ResolvedProject, new: &'c [ProjectFile], asm: &'a AssemblyEnv) -> (ResolvedProject, Vec<bool>) { borzoi_sema::resolve_project_files_incremental(old, was, new, asm) }
        phase_today_declaration(old: &'c [ProjectFile], was: &'c ResolvedProject, new: &'c [ProjectFile], asm: &'a AssemblyEnv) -> (ResolvedProject, Vec<bool>) { borzoi_sema::resolve_project_files_incremental(old, was, new, asm) }
        phase_replay_library_trees(asm: &'a AssemblyEnv, libs: Vec<LibInput>) -> Ctx<'a> { Ctx::new(asm, libs, "") }
        phase_replay_base(ctx: &'c Ctx<'a>) -> Env<'c, 'a> { Env::new(ctx) }
        phase_replay_custom_operations(ctx: &'c Ctx<'a>, files: &'f [&'f borzoi_cst::syntax::SyntaxNode], walk: &mut Walk<'static, 'c, 'a>) -> () { custom_operations(ctx, files, walk) }
        phase_replay_whole(walk: &mut Walk<'static, 'c, 'a>, paths: &'f [PathBuf], files: &'f [ProjectFile]) -> Vec<Vec<walk::Use>> { walk_project(walk, paths, files) }
        phase_replay_again(walk: &mut Walk<'static, 'c, 'a>, paths: &'f [PathBuf], files: &'f [ProjectFile]) -> Vec<Vec<walk::Use>> { walk_project(walk, paths, files) }
        phase_replay_one(walk: &mut Walk<'static, 'c, 'a>, path: &'f Path, file: &'f ProjectFile) -> () { walk_file(walk, path, file) }
        phase_replay_rest(walk: &mut Walk<'static, 'c, 'a>, paths: &'f [PathBuf], files: &'f [ProjectFile], from: usize) -> () {
            for (k, (p, f)) in paths.iter().zip(files).enumerate().skip(from) {
                walk.file = k as u32;
                walk_file(walk, p, f);
            }
        }
    }
}
use phase::*;

fn counted<T>(what: &str, out: &mut Vec<Value>, f: impl FnOnce() -> T) -> T {
    use std::sync::atomic::Ordering::Relaxed;
    let (a, b, t) = (ALLOCATIONS.load(Relaxed), BYTES.load(Relaxed), std::time::Instant::now());
    let r = f();
    let (t, a, b) = (t.elapsed(), ALLOCATIONS.load(Relaxed) - a, BYTES.load(Relaxed) - b);
    out.push(json!({"phase": what, "allocations": a, "bytes": b, "micros": t.as_micros() as u64}));
    r
}

/// One project, whole and after an edit. `NAME_ENV_EDIT` is the file edited
/// (`first`, `middle`, `last`), and each run makes both edits: a line of
/// comment at its head, and a module more at its foot.
fn perf(list: &[String]) {
    let [p] = list else { panic!("perf: one project") };
    let loaded = load(p);
    let refs = &loaded.fcs_extra_refs;
    let paths = loaded.parses.paths();
    let files = loaded.parses.files();
    // Each side starts with an environment that nothing has asked anything.
    let (cold, mine) = (environment(refs), environment(refs));
    let libs = libraries(&mine, refs, &assembly_name(Path::new(p)));
    let mut out = Vec::new();
    let was = counted("phase_today_whole", &mut out, || phase_today_whole(files, &cold));
    counted("phase_today_again", &mut out, || phase_today_again(files, &cold));

    let ctx = counted("phase_replay_library_trees", &mut out, || phase_replay_library_trees(&mine, libs));
    let env = counted("phase_replay_base", &mut out, || phase_replay_base(&ctx));
    let start = env.scope();
    let mut walk: Walk<'static, '_, '_> = Walk::new(env);
    let nodes: Vec<_> = files.iter().map(|f| f.file.syntax()).collect();
    counted("phase_replay_custom_operations", &mut out, || phase_replay_custom_operations(&ctx, &nodes, &mut walk));
    let uses = counted("phase_replay_whole", &mut out, || phase_replay_whole(&mut walk, paths, files));
    let lookups = walk.env.lookups.get();
    walk.env.leave(start);
    counted("phase_replay_again", &mut out, || phase_replay_again(&mut walk, paths, files));

    // A file that begins with `namespace` can be given another module.
    let texts = loaded.parses.texts();
    let can: Vec<usize> = (0..files.len()).filter(|&i| matches!(files[i].file, SourceFile::Impl(_)) && texts[i].contains("\nnamespace ") | texts[i].starts_with("namespace ") && !texts[i].contains("\n#if")).collect();
    let k = match std::env::var("NAME_ENV_EDIT").as_deref() {
        Ok("first") => *can.first().expect("a file to edit"),
        Ok("middle") => can[can.len() / 2],
        _ => *can.last().expect("a file to edit"),
    };
    let mut reused = Vec::new();
    for (what, text) in [("comment", format!("// A line more.\n{}", texts[k])), ("declaration", format!("{}\n\nnamespace NameEnvironmentSpike\n\nmodule More =\n    let one = 1\n", texts[k]))] {
        let q = borzoi_cst::parser::parse(&text);
        assert!(q.errors.is_empty(), "{}: the edited file parses", paths[k].display());
        let recovery = SyntaxRecovery::of(&q);
        let edited = SourceFile::Impl(borzoi_cst::syntax::ImplFile::cast(q.root).expect("a file"));
        let mut new: Vec<ProjectFile> = files.to_vec();
        new[k] = ProjectFile::new(edited, borzoi_sema::qualified_names(&files.iter().map(|f| f.file.clone()).collect::<Vec<_>>(), paths).swap_remove(k), recovery);
        let (_, kept) = if what == "comment" {
            counted("phase_today_comment", &mut out, || phase_today_comment(files, &was, &new, &cold))
        } else {
            counted("phase_today_declaration", &mut out, || phase_today_declaration(files, &was, &new, &cold))
        };
        reused.push(json!([what, kept.iter().filter(|k| **k).count()]));
        if what == "comment" {
            walk.env.leave(start);
            walk.signatures.clear();
            for i in 0..k {
                walk.file = i as u32;
                walk_file(&mut walk, &paths[i], &new[i]);
            }
            let before = walk.env.scope();
            walk.file = k as u32;
            counted("phase_replay_one", &mut out, || phase_replay_one(&mut walk, &paths[k], &new[k]));
            walk.env.leave(before);
            counted("phase_replay_rest", &mut out, || phase_replay_rest(&mut walk, paths, &new, k));
        }
    }
    println!("{}", json!({
        "project": assembly_name(Path::new(p)), "files": files.len(), "references": refs.len(), "edited": k, "reused by main": reused,
        "paths read": uses.iter().map(Vec::len).sum::<usize>(), "scans": lookups, "phases": out,
    }));
}
