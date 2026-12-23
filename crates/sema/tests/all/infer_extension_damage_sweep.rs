//! The extension-scope gate on files the parser recovered from (#794).
//!
//! A recovered file may declare, in text our parser could not read, an
//! extension member FCS's own recovery keeps, or open a namespace that holds
//! one. The gate must still decline every call such a member could join.
//!
//! The seeds (`tests/fixtures/ext_damage_seeds`) declare or open extensions
//! and call them in the shapes where recovered text has been misread: a call
//! before its declaration in a `type … and …` group, a call in an earlier
//! member of the class that declares a C#-style extension, operator members
//! (`(*)` and `( .. .. )` among them), active-pattern members, `open` and
//! `open type` of a namespace with extensions, damage three declarations
//! before the extension, and records, unions and exceptions whose intrinsic
//! `with` members must not count. The `damaged_` seeds are counterexamples
//! found by an earlier run of this sweep. Each seed is perturbed three ways at
//! each of its tokens: the token deleted, a junk token ([`JUNK`]) inserted
//! before it, or its line truncated from it. FCS checks every case alone
//! (the census oracle). The gate reads an env of exactly the references the
//! census checked against ([`oracle_env`]).
//!
//! # The properties
//!
//! 1. **Soundness at the call.** Wherever FCS binds a use to an extension
//!    member (`IsExtension`), the gate declines that name, in that call
//!    shape (`IsInstance`), at the use.
//! 2. **Completeness of the declared names** (call-free). Every extension
//!    member FCS declares in the file (`IsExtension` on an augmentation's
//!    member, `IsCSharpExtension` on a C#-style method) is a name the file
//!    may declare: its tree's names or its damage's.
//! 3. **Monotonicity** (FCS-free, [`deleting_a_token_keeps_every_decline`]).
//!    Deleting one token of a clean seed, where that leaves the parser
//!    recovering, keeps the gate declining each name the clean seed declined,
//!    except the names the deletion touches. Deleting a keyword that
//!    introduces a declaration (`open`, `member`) removes the declaration, so
//!    those deletions are property 2's alone.
//!
//! 4. **The next file** ([`sampled_next_file`]). Each case of a seed but
//!    those [`NOT_BEFORE_A_READER`] names is also the first file of a
//!    two-file project whose second is its clean seed's [`reader`],
//!    which opens what the seed declares and repeats its extension calls.
//!    FCS checks the pair as one project (the resident `census-project`
//!    request), and wherever it binds a use in the reader to an extension
//!    member, the reader's gate declines that name in that call shape: the
//!    first file's names, damage included, reach the next file through the
//!    fold. The pair is folded cold and also reached from the clean seed's
//!    pair by editing the first file, folded incrementally, which must equal
//!    the cold fold. Each pair is its own project: packed into one Compile
//!    list, damaged headers and `[<AutoOpen>]` modules would leak between
//!    them.
//!
//! 5. **A damaged signature** ([`sampled_signatures`]). The signature seeds
//!    (`tests/fixtures/ext_damage_sig_seeds`: `<name>.fsi`, `<name>.fs` and
//!    a clean reader, `<name>.reader`) are compiled in that order, each
//!    perturbation applied to the signature alone. Wherever FCS binds a use
//!    in the reader to an extension member, the reader's gate declines that
//!    name in that call shape; and every extension member FCS declares in
//!    the signature is a name the signature's `extension_names()` may have.
//!    Some seeds' implementations lack a member their signature declares,
//!    so that the reader's decline can come from the signature's names alone.
//!
//! The ordinary suite runs every seed unperturbed and a fixed sample of the
//! perturbations ([`SAMPLE`]); [`full_sweep`], [`full_sweep_next_file`] and
//! [`full_sweep_signatures`] (ignored, a pre-push gate) run them all.

use borzoi_sema::FcsRange as _;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Mutex;

use borzoi_assembly::Ecma335Assembly;
use borzoi_assembly::op_name::compile_op_name;
use borzoi_cst::parser::{parse, parse_sig};
use borzoi_cst::syntax::{AstNode, ImplFile, SigFile, SyntaxNode, TextRange};
use borzoi_oracle_harness::fcs_position::LineIndex;
use borzoi_oracle_harness::par_map::par_map;
use borzoi_sema::{
    AssemblyEnv, ExtensionNames, ProjectFile, ResolvedProject, SourceFile, SyntaxRecovery,
    qualified_names, resolve_project_files, resolve_project_files_incremental,
};

use crate::common::{
    CensusUse, FileCensus, fixture_tree, full_bcl_env, invoke_fcs_dump_census,
    invoke_fcs_dump_census_project_resident, parse_census_jsonl,
};

/// How many perturbed cases the ordinary suite checks, about.
const SAMPLE: u64 = 300;

/// What a perturbation inserts before a token: delimiters, keywords that open
/// or close a declaration, and a comment opener.
const JUNK: [&str; 31] = [
    "(", ")", "=", ".", ",", ";", "|", "[", "]", "{", "}", "\"", "->", "<", ">", "@", "(*", "with",
    "end", "type", "member", "static", "new", "and", "let", "in", "do", "then", "else", "begin",
    "module",
];

/// The characters an F# operator is spelled with.
const OPERATOR_CHARS: &str = "!%&*+-./<=>?@^|~:$";

/// The seeds whose `with` members are intrinsic (an augmentation of a type
/// declared in the same file, or of a record, union or exception): FCS
/// declares and binds no extension in them, and the sweep must agree.
const CONTROLS: [&str; 2] = [
    "intrinsic_call_before_augmentation",
    "intrinsic_with_members",
];

/// The tokens whose deletion changes what a file declares or opens rather
/// than only how well it parses: without one, the declaration it introduces
/// is gone, for FCS as for us, so a decline it made may go with it.
const DECLARING_TOKENS: [&str; 18] = [
    "open",
    "member",
    "static",
    "override",
    "default",
    "abstract",
    "val",
    "new",
    "type",
    "with",
    "and",
    "interface",
    "inherit",
    "module",
    "namespace",
    "rec",
    "[<",
    ">]",
];

/// The accessor spellings a member name may be called by.
const ACCESSOR_PREFIXES: [&str; 4] = ["get_", "set_", "add_", "remove_"];

/// One seed: its file stem and its text.
struct Seed {
    name: String,
    source: String,
}

fn seeds() -> Vec<Seed> {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/ext_damage_seeds"
    );
    let mut seeds: Vec<Seed> = std::fs::read_dir(dir)
        .expect("the seed directory")
        .map(|entry| entry.expect("a seed").path())
        .filter(|path| path.extension().is_some_and(|e| e == "fs"))
        .map(|path| Seed {
            name: path
                .file_stem()
                .expect("a file stem")
                .to_string_lossy()
                .into_owned(),
            source: std::fs::read_to_string(&path).expect("a seed's text"),
        })
        .collect();
    seeds.sort_by(|a, b| a.name.cmp(&b.name));
    assert!(seeds.len() >= 20, "{} seeds", seeds.len());
    seeds
}

/// One perturbation of a seed at one of its tokens.
#[derive(Debug, Clone, Copy)]
enum Perturbation {
    Delete,
    Insert(&'static str),
    Truncate,
}

impl Perturbation {
    fn all() -> impl Iterator<Item = Perturbation> {
        [Perturbation::Delete, Perturbation::Truncate]
            .into_iter()
            .chain(JUNK.into_iter().map(Perturbation::Insert))
    }

    fn apply(self, source: &str, at: TextRange) -> String {
        let (start, end) = (usize::from(at.start()), usize::from(at.end()));
        match self {
            Perturbation::Delete => format!("{}{}", &source[..start], &source[end..]),
            Perturbation::Insert(junk) => {
                format!("{}{junk} {}", &source[..start], &source[start..])
            }
            Perturbation::Truncate => {
                let eol = source[start..]
                    .find('\n')
                    .map_or(source.len(), |k| start + k);
                format!("{}{}", &source[..start], &source[eol..])
            }
        }
    }
}

/// The non-trivia tokens of `source` as our parser reads it.
fn significant_tokens(source: &str) -> Vec<(TextRange, String)> {
    tokens_of(&parse(source).root)
}

/// The non-trivia tokens of the tree rooted at `root`.
fn tokens_of(root: &SyntaxNode) -> Vec<(TextRange, String)> {
    root.descendants_with_tokens()
        .filter_map(|el| el.into_token())
        .filter(|t| !t.kind().is_trivia() && !t.fcs_range().is_empty())
        .map(|t| (t.fcs_range(), t.text().to_string()))
        .collect()
}

/// One file FCS and the gate are both asked about.
struct Case {
    label: String,
    source: String,
}

/// Every seed unperturbed, and every perturbation of it (each distinct text
/// once a seed). A text is kept under each seed that spells it, as
/// [`pair_cases`] reads the label's seed for its clean file and reader: a
/// perturbation of one seed that spells another seed exactly is a case of
/// both.
fn all_cases(seeds: &[Seed]) -> Vec<Case> {
    let mut cases = Vec::new();
    for seed in seeds {
        let mut seen = HashSet::new();
        let mut push = |label: String, source: String| {
            if seen.insert(source.clone()) {
                cases.push(Case { label, source });
            }
        };
        push(format!("{}/clean", seed.name), seed.source.clone());
        for (range, _) in significant_tokens(&seed.source) {
            for p in Perturbation::all() {
                push(
                    format!("{}/{p:?}@{}", seed.name, u32::from(range.start())),
                    p.apply(&seed.source, range),
                );
            }
        }
    }
    cases
}

/// FNV-1a, for a sample that is fixed across runs and platforms.
fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The env built from exactly the references the census checked every case
/// against, so the gate cannot miss an extension FCS reads in an assembly
/// the env lacks, nor see one FCS cannot. One env is built for each reference
/// set a census reports, once a run.
fn oracle_env(census: &[FileCensus]) -> &'static AssemblyEnv {
    static ENVS: Mutex<Vec<(Vec<String>, &'static AssemblyEnv)>> = Mutex::new(Vec::new());
    let sets: BTreeSet<&Vec<String>> = census
        .iter()
        .filter(|f| f.ok)
        .map(|f| {
            f.references
                .as_ref()
                .unwrap_or_else(|| panic!("{} reports no reference set", f.path))
        })
        .collect();
    assert_eq!(
        sets.len(),
        1,
        "the census checked against {} reference sets",
        sets.len()
    );
    let paths = (*sets.first().expect("one set")).clone();
    let mut envs = ENVS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, env)) = envs.iter().find(|(built_for, _)| *built_for == paths) {
        return env;
    }
    let env: &'static AssemblyEnv = {
        let bytes: Vec<Vec<u8>> = paths
            .iter()
            .map(|p| std::fs::read(p).unwrap_or_else(|e| panic!("read reference {p}: {e}")))
            .collect();
        let views: Vec<Ecma335Assembly> = bytes
            .iter()
            .zip(&paths)
            .map(|(b, p)| {
                Ecma335Assembly::parse(b).unwrap_or_else(|e| panic!("parse reference {p}: {e:?}"))
            })
            .collect();
        Box::leak(Box::new(
            AssemblyEnv::from_views(&views).expect("an env of the census's references"),
        ))
    };
    envs.push((paths, env));
    env
}

/// One file resolved alone, as the gate sees it.
struct Resolved {
    project: ResolvedProject,
    env: &'static AssemblyEnv,
    recovered: bool,
}

impl Resolved {
    fn of(source: &str, env: &'static AssemblyEnv) -> Resolved {
        let parsed = parse(source);
        let recovered = !parsed.errors.is_empty();
        let recovery = SyntaxRecovery::of(&parsed);
        let file = ImplFile::cast(parsed.root.clone()).expect("an implementation file");
        let files = vec![SourceFile::Impl(file)];
        let project: Vec<ProjectFile> = files
            .iter()
            .cloned()
            .zip(qualified_names(&files, &["Case.fs".into()]))
            .map(|(f, q)| ProjectFile::new(f, q, recovery.clone()))
            .collect();
        Resolved {
            project: resolve_project_files(&project, env),
            env,
            recovered,
        }
    }

    /// Whether the gate declines a call of `name` in shape `is_static`.
    fn declines(&self, name: &str, is_static: bool) -> bool {
        borzoi_sema::test_support::extension_gate_decline(
            self.project.file(0),
            self.env,
            name,
            is_static,
        )
        .is_some()
    }

    /// The extension-member names the file may declare.
    fn declared(&self) -> ExtensionNames {
        self.project.file(0).extension_names()
    }
}

/// The member name `text` (the text of an FCS use's range) spells, compiled
/// as the gate is asked it. `None` for text that spells no single name.
fn member_name(text: &str) -> Option<String> {
    // An operator's definition, its range with or without the parentheses:
    // `(*)`, `( .. .. )`, `+.@`.
    let inner = text
        .strip_prefix('(')
        .and_then(|t| t.strip_suffix(')'))
        .unwrap_or(text);
    let joined: String = inner.chars().filter(|c| !c.is_whitespace()).collect();
    if !joined.is_empty() && joined.chars().all(|c| OPERATOR_CHARS.contains(c)) {
        return Some(match joined.as_str() {
            "*" => "op_Multiply".to_string(),
            "...." => "op_RangeStep".to_string(),
            other => compile_op_name(other).into_owned(),
        });
    }
    // The last segment after a `.` outside double backticks.
    let mut quoted = false;
    let mut last = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"``") {
            quoted = !quoted;
            i += 2;
            continue;
        }
        if bytes[i] == b'.' && !quoted {
            last = i + 1;
        }
        i += 1;
    }
    let spelled = &text[last..];
    let quoted = spelled
        .strip_prefix("``")
        .and_then(|t| t.strip_suffix("``"));
    // A quoted name holding a space is that text, which no operator spells.
    if let Some(quoted) = quoted.filter(|q| q.chars().any(char::is_whitespace)) {
        return Some(quoted.to_string());
    }
    let name = quoted.unwrap_or(spelled);
    if name.is_empty() || name.chars().any(char::is_whitespace) {
        return None;
    }
    Some(compile_op_name(name).into_owned())
}

/// What grading one case found.
#[derive(Default)]
struct Graded {
    violations: Vec<String>,
    calls: usize,
    declarations: usize,
    /// Whether our parser recovered from the case.
    recovered: bool,
}

/// Grade `case` against FCS's census `uses` of it.
fn grade(case: &Case, uses: &[CensusUse], env: &'static AssemblyEnv) -> Graded {
    let resolved = Resolved::of(&case.source, env);
    let declared = resolved.declared();
    let index = LineIndex::new(&case.source);
    let mut graded = Graded {
        recovered: resolved.recovered,
        ..Graded::default()
    };
    for u in uses.iter().filter(|u| u.is_member) {
        let (start, end) = u.use_range_bytes(&index);
        let Some(text) = case.source.get(start..end) else {
            continue;
        };
        let Some(name) = member_name(text) else {
            continue;
        };
        if u.is_from_definition {
            if !(u.is_extension || u.is_csharp_extension) {
                continue;
            }
            // A C#-style method is declared static and called on a value.
            let is_static = !u.is_csharp_extension && !u.is_instance;
            graded.declarations += 1;
            if !declared.may_have(&name, is_static) {
                graded.violations.push(format!(
                    "{}: FCS declares extension `{name}` (static: {is_static}) at {start}, \
                     which the file's names miss\n{}",
                    case.label, case.source
                ));
            }
        } else if u.is_extension {
            let is_static = !u.is_instance;
            graded.calls += 1;
            if !resolved.declines(&name, is_static) {
                graded.violations.push(format!(
                    "{}: FCS binds `{text}` at {start} to an extension `{name}` \
                     (static: {is_static}), which the gate lets stand\n{}",
                    case.label, case.source
                ));
            }
        }
    }
    graded
}

/// Grade `cases`, each checked alone by FCS, and assert properties 1 and 2
/// hold on every one; each unperturbed seed must also grade something, or
/// nothing at all for the control whose `with` members are intrinsic.
fn check(cases: &[Case]) {
    let rows: Vec<(String, &str)> = cases
        .iter()
        .enumerate()
        .map(|(k, c)| (format!("case_{k}.fs"), c.source.as_str()))
        .collect();
    let rows_ref: Vec<(&str, &str)> = rows.iter().map(|(p, s)| (p.as_str(), *s)).collect();
    let (_, written) = fixture_tree("ext_damage_sweep", &rows_ref);
    let paths: Vec<_> = written.iter().map(|(p, _)| p.clone()).collect();
    let census = parse_census_jsonl(&invoke_fcs_dump_census(&paths));
    let env = oracle_env(&census);
    let by_path: HashMap<String, _> = census
        .iter()
        .map(|c| {
            let name = std::path::Path::new(&c.path)
                .file_name()
                .expect("a file name")
                .to_string_lossy()
                .into_owned();
            (name, c)
        })
        .collect();

    let graded = par_map(cases.len(), |k| {
        let case = &cases[k];
        let Some(file) = by_path.get(&format!("case_{k}.fs")).filter(|c| c.ok) else {
            return Graded {
                violations: vec![format!("{}: FCS did not check it", case.label)],
                ..Graded::default()
            };
        };
        let mut graded = grade(case, &file.uses, env);
        if let Some(seed) = case.label.strip_suffix("/clean") {
            let control = CONTROLS.contains(&seed);
            let graded_any = graded.calls + graded.declarations > 0;
            if graded_any == control {
                graded.violations.push(format!(
                    "{}: {} calls and {} declarations graded",
                    case.label, graded.calls, graded.declarations
                ));
            }
        }
        graded
    });
    let calls: usize = graded.iter().map(|g| g.calls).sum();
    let declarations: usize = graded.iter().map(|g| g.declarations).sum();
    let recovered = graded.iter().filter(|g| g.recovered).count();
    let violations: Vec<String> = graded.into_iter().flat_map(|g| g.violations).collect();
    eprintln!(
        "{} cases ({recovered} recovered): {calls} extension calls and {declarations} extension \
         declarations graded, {} violations",
        cases.len(),
        violations.len()
    );
    report(&violations);
}

/// Print every violation, then fail on the first few.
fn report(violations: &[String]) {
    for v in violations {
        eprintln!("{v}");
    }
    assert!(
        violations.is_empty(),
        "{} violations; the first 20:\n{}",
        violations.len(),
        violations
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// Every seed's unperturbed text is graded under its own `/clean` label,
/// even where it spells exactly a perturbation of another seed (as
/// `damaged_active_pattern_member` spells one of `active_pattern_member`).
#[test]
fn every_seed_keeps_its_clean_case() {
    let seeds = seeds();
    let cases = all_cases(&seeds);
    let clean: HashSet<&str> = cases
        .iter()
        .filter_map(|c| c.label.strip_suffix("/clean"))
        .collect();
    let missing: Vec<&str> = seeds
        .iter()
        .map(|s| s.name.as_str())
        .filter(|name| !clean.contains(name))
        .collect();
    assert!(missing.is_empty(), "seeds with no clean case: {missing:?}");
}

/// A perturbation of one seed that spells another seed exactly is a case of
/// both: of the perturbed seed, so its pair (that seed's clean file edited
/// into the other's text, before that seed's reader) is graded, and of the
/// other seed as its `/clean` case; and the seeds hold such a perturbation.
#[test]
fn a_perturbation_spelling_another_seed_stays_its_own_seeds() {
    let seeds = seeds();
    let cases = all_cases(&seeds);
    let mut spelled = 0;
    for a in &seeds {
        let texts: HashSet<String> = significant_tokens(&a.source)
            .into_iter()
            .flat_map(|(range, _)| Perturbation::all().map(move |p| p.apply(&a.source, range)))
            .collect();
        for b in seeds
            .iter()
            .filter(|b| b.name != a.name && texts.contains(&b.source))
        {
            spelled += 1;
            let prefix = format!("{}/", a.name);
            assert!(
                cases
                    .iter()
                    .any(|c| c.label.starts_with(&prefix) && c.source == b.source),
                "{} spells {} under no case of its own",
                a.name,
                b.name
            );
            let clean = format!("{}/clean", b.name);
            assert!(
                cases
                    .iter()
                    .any(|c| c.label == clean && c.source == b.source),
                "{} spells {}, which has no clean case",
                a.name,
                b.name
            );
        }
    }
    assert!(spelled > 0, "no perturbation of a seed spells another seed");
}

#[test]
fn sampled_perturbations() {
    let cases = all_cases(&seeds());
    let stride = (cases.len() as u64 / SAMPLE).max(1);
    let sample: Vec<Case> = cases
        .into_iter()
        .filter(|c| c.label.ends_with("/clean") || fnv(&c.label).is_multiple_of(stride))
        .collect();
    check(&sample);
}

#[test]
#[ignore = "every perturbation of every seed: a pre-push gate"]
fn full_sweep() {
    check(&all_cases(&seeds()));
}

// ============================================================================
// The next file (#864)
// ============================================================================

/// The reader of a clean seed: a second file that opens what the seed opens
/// outside itself (an `open` whose first segment names nothing the seed
/// declares, `System.Linq` say) and every namespace and module the seed
/// declares ([`declared_paths`]), and makes again each extension call FCS
/// binds in the clean seed's `let`s, each in a binding of its own. Calls only
/// in members or nested expressions are not repeated.
fn reader(seed: &str, clean_uses: &[CensusUse]) -> String {
    let index = LineIndex::new(seed);
    let lines: Vec<&str> = seed.lines().collect();
    let mut calls: Vec<&str> = Vec::new();
    for u in clean_uses
        .iter()
        .filter(|u| u.is_member && u.is_extension && !u.is_from_definition)
    {
        let (start, _) = u.use_range_bytes(&index);
        let line = seed[..start].matches('\n').count();
        let Some(rhs) = lines
            .get(line)
            .map(|l| l.trim())
            .filter(|l| l.starts_with("let "))
            .and_then(|l| l.split_once(" = "))
            .map(|(_, rhs)| rhs)
        else {
            continue;
        };
        if !calls.contains(&rhs) {
            calls.push(rhs);
        }
    }
    let declared = declared_paths(seed);
    let own: HashSet<&str> = declared.iter().flat_map(|p| p.split('.')).collect();
    let mut out = String::from("module Reader\n");
    for line in seed.lines().map(str::trim) {
        let Some(path) = line.strip_prefix("open ") else {
            continue;
        };
        let path = path.strip_prefix("type ").unwrap_or(path);
        if path
            .split('.')
            .next()
            .is_some_and(|first| !own.contains(first))
        {
            out.push_str(&format!("{line}\n"));
        }
    }
    for path in &declared {
        out.push_str(&format!("open {path}\n"));
    }
    for (k, call) in calls.iter().enumerate() {
        out.push_str(&format!("let r{k} = {call}\n"));
    }
    out
}

/// Every namespace and module path a seed declares, in order: a
/// `namespace` line, a top-level `module` header, and each `module X =`
/// nested by its indentation in the namespace or module around it (an
/// attribute on the line, an access modifier and `rec` set aside).
fn declared_paths(seed: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut base: Vec<String> = Vec::new();
    let mut nested: Vec<(usize, Vec<String>)> = Vec::new();
    for line in seed.lines() {
        let indent = line.len() - line.trim_start().len();
        let mut text = line.trim();
        // An attribute on the declaration's own line.
        if text.starts_with("[<")
            && let Some((_, rest)) = text.split_once(">]")
        {
            text = rest.trim_start();
        }
        let strip_rec = |rest: &str| {
            let mut rest = rest.trim_start();
            for modifier in ["private ", "internal ", "public ", "rec "] {
                rest = rest.strip_prefix(modifier).unwrap_or(rest);
            }
            rest.trim().to_string()
        };
        let segments = |name: &str| name.split('.').map(str::to_string).collect::<Vec<_>>();
        if let Some(rest) = text.strip_prefix("namespace ") {
            base = segments(&strip_rec(rest));
            nested.clear();
            paths.push(base.join("."));
        } else if let Some(rest) = text.strip_prefix("module ") {
            let rest = strip_rec(rest);
            if let Some(name) = rest.strip_suffix('=') {
                while nested.last().is_some_and(|(at, _)| *at >= indent) {
                    nested.pop();
                }
                let mut path = nested
                    .last()
                    .map_or_else(|| base.clone(), |(_, p)| p.clone());
                path.push(name.trim().to_string());
                paths.push(path.join("."));
                nested.push((indent, path));
            } else {
                base = segments(&rest);
                nested.clear();
                paths.push(base.join("."));
            }
        }
    }
    paths
}

/// A two-file case: a seed, clean or perturbed, and its clean seed's reader.
struct PairCase {
    label: String,
    /// The clean seed, from which the first file is reached by an edit.
    clean: String,
    first: String,
    reader: String,
}

/// What grading one pair found.
#[derive(Default)]
struct PairGraded {
    violations: Vec<String>,
    /// Reader calls FCS binds to an extension.
    calls: usize,
    /// Whether our parser recovered from the first file.
    recovered: bool,
    /// Whether the incremental fold reused the reader's resolution.
    reused_reader: bool,
}

/// Parse `sources` (file name and text; a name ending `.fsi` is a
/// signature) as a Compile list.
fn compile_list(sources: &[(&str, &str)]) -> Vec<ProjectFile> {
    let parsed: Vec<(SourceFile, SyntaxRecovery)> = sources
        .iter()
        .map(|(name, s)| {
            if name.ends_with(".fsi") {
                let p = parse_sig(s);
                let recovery = SyntaxRecovery::of(&p);
                (
                    SourceFile::Sig(SigFile::cast(p.root).expect("a signature file")),
                    recovery,
                )
            } else {
                let p = parse(s);
                let recovery = SyntaxRecovery::of(&p);
                (
                    SourceFile::Impl(ImplFile::cast(p.root).expect("an implementation file")),
                    recovery,
                )
            }
        })
        .collect();
    let files: Vec<SourceFile> = parsed.iter().map(|(f, _)| f.clone()).collect();
    let paths: Vec<std::path::PathBuf> = sources.iter().map(|(p, _)| (*p).into()).collect();
    parsed
        .into_iter()
        .zip(qualified_names(&files, &paths))
        .map(|((file, recovery), qnof)| ProjectFile::new(file, qnof, recovery))
        .collect()
}

/// Grade one pair: FCS checks the two files as one project, and wherever it
/// binds a use in the reader to an extension member, the reader's gate must
/// decline that name in that call shape. The project is folded cold and
/// also reached from the clean seed's project by editing the first file,
/// folded with `resolve_project_files_incremental`, which must equal the cold
/// fold.
fn grade_pair(case: &PairCase) -> PairGraded {
    let rows = [
        ("A.fs", case.first.as_str()),
        ("B.fs", case.reader.as_str()),
    ];
    let (_, written) = fixture_tree("ext_damage_next_file", &rows);
    let paths: Vec<&std::path::Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let census = invoke_fcs_dump_census_project_resident(&paths);
    let mut graded = PairGraded {
        recovered: !parse(&case.first).errors.is_empty(),
        ..PairGraded::default()
    };
    let Some(reader_census) = census.get(1).filter(|c| c.ok) else {
        graded
            .violations
            .push(format!("{}: FCS did not check the reader", case.label));
        return graded;
    };
    let env = oracle_env(&census[..]);

    let clean_files = compile_list(&[("A.fs", &case.clean), ("B.fs", &case.reader)]);
    let clean = resolve_project_files(&clean_files, env);
    let mut edited = compile_list(&[("A.fs", &case.first), ("B.fs", &case.reader)]);
    // The reader is unedited: the same tree, as an editor's fold sees it.
    edited[1] = clean_files[1].clone();
    let cold = resolve_project_files(&edited, env);
    let (incremental, reused) =
        resolve_project_files_incremental(&clean_files, &clean, &edited, env);
    graded.reused_reader = reused[1];
    if incremental != cold {
        graded.violations.push(format!(
            "{}: the incremental fold differs from the cold fold\n{}",
            case.label, case.first
        ));
    }

    let index = LineIndex::new(&case.reader);
    for u in reader_census
        .uses
        .iter()
        .filter(|u| u.is_member && u.is_extension && !u.is_from_definition)
    {
        let (start, end) = u.use_range_bytes(&index);
        let Some(text) = case.reader.get(start..end) else {
            continue;
        };
        let Some(name) = member_name(text) else {
            continue;
        };
        let is_static = !u.is_instance;
        graded.calls += 1;
        for (fold, project) in [("cold", &cold), ("incremental", &incremental)] {
            let declined = borzoi_sema::test_support::extension_gate_decline(
                project.file(1),
                env,
                &name,
                is_static,
            )
            .is_some();
            if !declined {
                graded.violations.push(format!(
                    "{}: FCS binds the reader's `{text}` at {start} to an extension `{name}` \
                     (static: {is_static}), which the {fold} fold's gate lets stand\n\
                     {}\n--- B.fs\n{}",
                    case.label, case.first, case.reader
                ));
            }
        }
    }
    graded
}

/// Seeds left out of the next-file pairs: their own `open` is damaged, and
/// [`reader`] copies it, so their reader is no clean file (its damaged open
/// declines every assembly extension's name whatever the first file holds).
const NOT_BEFORE_A_READER: &[&str] = &["damaged_open_bcl_namespace"];

/// Every case of [`all_cases`] as the first file of a two-file project whose
/// second is its seed's reader, but for the seeds [`NOT_BEFORE_A_READER`]
/// names. Every reader parses without errors.
fn pair_cases(seeds: &[Seed], cases: Vec<Case>) -> Vec<PairCase> {
    for name in NOT_BEFORE_A_READER {
        assert!(
            seeds.iter().any(|s| s.name == *name),
            "{name} is left out, and is no seed"
        );
    }
    let seeds: Vec<&Seed> = seeds
        .iter()
        .filter(|s| !NOT_BEFORE_A_READER.contains(&s.name.as_str()))
        .collect();
    let rows: Vec<(String, &str)> = seeds
        .iter()
        .map(|s| (format!("{}.fs", s.name), s.source.as_str()))
        .collect();
    let rows_ref: Vec<(&str, &str)> = rows.iter().map(|(p, s)| (p.as_str(), *s)).collect();
    let (_, written) = fixture_tree("ext_damage_next_file_seeds", &rows_ref);
    let paths: Vec<_> = written.iter().map(|(p, _)| p.clone()).collect();
    let census = parse_census_jsonl(&invoke_fcs_dump_census(&paths));
    let readers: HashMap<&str, (String, String)> = seeds
        .iter()
        .map(|seed| {
            let file = census
                .iter()
                .find(|c| c.path.ends_with(&format!("/{}.fs", seed.name)) && c.ok)
                .unwrap_or_else(|| panic!("{}: FCS did not check the seed", seed.name));
            let reader = reader(&seed.source, &file.uses);
            let errors = parse(&reader).errors;
            assert!(
                errors.is_empty(),
                "{}: the reader does not parse cleanly: {errors:?}\n{reader}",
                seed.name
            );
            (seed.name.as_str(), (seed.source.clone(), reader))
        })
        .collect();
    cases
        .into_iter()
        .filter_map(|case| {
            let seed = case.label.split('/').next().expect("a seed's name");
            let (clean, reader) = readers.get(seed)?.clone();
            Some(PairCase {
                label: case.label,
                clean,
                first: case.source,
                reader,
            })
        })
        .collect()
}

/// Grade every pair, and assert the claim holds on each; that each clean
/// seed's reader that repeats a call has one FCS binds to an extension
/// graded; that some reader after a perturbed, recovered first file has one;
/// and that the incremental fold reused some reader after an edited first
/// file.
fn check_pairs(pairs: &[PairCase]) {
    let mut graded = par_map(pairs.len(), |k| grade_pair(&pairs[k]));
    for (pair, g) in pairs.iter().zip(graded.iter_mut()) {
        let repeats = pair.reader.lines().any(|l| l.starts_with("let r"));
        if pair.label.ends_with("/clean") && repeats && g.calls == 0 {
            g.violations.push(format!(
                "{}: the reader repeats a call, and none is graded\n--- B.fs\n{}",
                pair.label, pair.reader
            ));
        }
    }
    let clean_calls: usize = pairs
        .iter()
        .zip(&graded)
        .filter(|(p, _)| p.label.ends_with("/clean"))
        .map(|(_, g)| g.calls)
        .sum();
    let recovered_with_calls = pairs
        .iter()
        .zip(&graded)
        .filter(|(p, g)| !p.label.ends_with("/clean") && g.recovered && g.calls > 0)
        .count();
    // A clean pair edits nothing, so its reader's reuse shows nothing.
    let reused = pairs
        .iter()
        .zip(&graded)
        .filter(|(p, g)| !p.label.ends_with("/clean") && g.reused_reader)
        .count();
    let recovered = graded.iter().filter(|g| g.recovered).count();
    let calls: usize = graded.iter().map(|g| g.calls).sum();
    let violations: Vec<String> = graded.into_iter().flat_map(|g| g.violations).collect();
    eprintln!(
        "{} pairs ({recovered} with a recovered first file, {recovered_with_calls} perturbed ones \
         with a graded reader call; {reused} readers reused after an edit): {calls} reader calls graded \
         ({clean_calls} after clean seeds), {} violations",
        pairs.len(),
        violations.len()
    );
    report(&violations);
    assert!(clean_calls > 0, "no clean seed's reader has a graded call");
    assert!(
        recovered_with_calls > 0,
        "no perturbed, recovered first file leaves a graded reader call"
    );
    assert!(
        reused > 0,
        "the incremental fold reused no reader after an edited first file"
    );
}

/// The next file's gate after every seed unperturbed and a fixed sample of
/// its perturbations, as [`sampled_perturbations`] draws them.
#[test]
fn sampled_next_file() {
    let seeds = seeds();
    let cases = all_cases(&seeds);
    let stride = (cases.len() as u64 / SAMPLE).max(1);
    let sample: Vec<Case> = cases
        .into_iter()
        .filter(|c| c.label.ends_with("/clean") || fnv(&c.label).is_multiple_of(stride))
        .collect();
    check_pairs(&pair_cases(&seeds, sample));
}

#[test]
#[ignore = "every perturbation of every seed, before a reader: a pre-push gate"]
fn full_sweep_next_file() {
    let seeds = seeds();
    let cases = all_cases(&seeds);
    check_pairs(&pair_cases(&seeds, cases));
}

// ============================================================================
// A damaged signature (#863)
// ============================================================================

/// One signature seed (`tests/fixtures/ext_damage_sig_seeds`): a signature
/// (`<name>.fsi`), its implementation (`<name>.fs`) and a clean reader
/// (`<name>.reader`), compiled in that order.
struct SigSeed {
    name: String,
    signature: String,
    implementation: String,
    reader: String,
}

/// What each clean signature seed grades: the reader calls FCS binds to an
/// extension, and the extension members FCS declares in the signature.
/// Pinned exactly, so a seed that stops reaching what it covers fails.
/// `intrinsic_with` is the control: its `with` members augment a type of the
/// same file, so FCS declares and binds no extension through them.
/// `csharp_member`'s `[<Extension>] val` is a module value, no member, which
/// grades nothing.
const SIG_CLEAN_GRADES: &[(&str, usize, usize)] = &[
    ("active_pattern_member", 2, 2),
    ("augmentation_members", 3, 3),
    ("auto_open_module", 1, 1),
    ("csharp_member", 1, 1),
    ("csharp_sig_only", 1, 1),
    ("intrinsic_with", 0, 0),
    ("sig_only_members", 2, 2),
];

fn sig_seeds() -> Vec<SigSeed> {
    let dir = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/ext_damage_sig_seeds"
    ));
    let read = |name: &str, ext: &str| {
        std::fs::read_to_string(dir.join(format!("{name}.{ext}")))
            .unwrap_or_else(|e| panic!("{name}.{ext}: {e}"))
    };
    let mut seeds: Vec<SigSeed> = std::fs::read_dir(dir)
        .expect("the signature seed directory")
        .map(|entry| entry.expect("a seed").path())
        .filter(|path| path.extension().is_some_and(|e| e == "fsi"))
        .map(|path| {
            let name = path
                .file_stem()
                .expect("a file stem")
                .to_string_lossy()
                .into_owned();
            SigSeed {
                signature: read(&name, "fsi"),
                implementation: read(&name, "fs"),
                reader: read(&name, "reader"),
                name,
            }
        })
        .collect();
    seeds.sort_by(|a, b| a.name.cmp(&b.name));
    assert!(seeds.len() >= 6, "{} signature seeds", seeds.len());
    seeds
}

/// One signature, clean or perturbed, before its seed's clean
/// implementation and reader.
struct SigCase<'a> {
    label: String,
    seed: &'a SigSeed,
    signature: String,
}

/// Every signature seed unperturbed, and every perturbation of its
/// signature alone (each distinct text once).
fn sig_cases(seeds: &[SigSeed]) -> Vec<SigCase<'_>> {
    let mut seen = HashSet::new();
    let mut cases = Vec::new();
    for seed in seeds {
        let mut push = |label: String, signature: String| {
            if seen.insert((seed.name.clone(), signature.clone())) {
                cases.push(SigCase {
                    label,
                    seed,
                    signature,
                });
            }
        };
        push(format!("{}/clean", seed.name), seed.signature.clone());
        for (range, _) in tokens_of(&parse_sig(&seed.signature).root) {
            for p in Perturbation::all() {
                push(
                    format!("{}/{p:?}@{}", seed.name, u32::from(range.start())),
                    p.apply(&seed.signature, range),
                );
            }
        }
    }
    cases
}

/// What grading one signature case found.
#[derive(Default)]
struct SigGraded {
    violations: Vec<String>,
    /// Reader calls FCS binds to an extension.
    calls: usize,
    /// Extension members FCS declares in the signature.
    declarations: usize,
    /// Whether our parser recovered from the signature.
    recovered: bool,
}

/// Grade one signature case: FCS checks the signature, the implementation
/// and the reader as one project. (1) Wherever FCS binds a use in the reader
/// to an extension member, the reader's gate declines that name in that call
/// shape. (2) Every extension member FCS declares in the signature is a name
/// the signature's `extension_names()` may have. A file FCS does not check
/// grades nothing.
fn grade_sig(case: &SigCase<'_>) -> SigGraded {
    let rows = [
        ("A.fsi", case.signature.as_str()),
        ("A.fs", case.seed.implementation.as_str()),
        ("B.fs", case.seed.reader.as_str()),
    ];
    let (_, written) = fixture_tree("ext_damage_signature", &rows);
    let paths: Vec<&std::path::Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let census = invoke_fcs_dump_census_project_resident(&paths);
    let mut graded = SigGraded {
        recovered: !parse_sig(&case.signature).errors.is_empty(),
        ..SigGraded::default()
    };
    if !census.iter().any(|c| c.ok) {
        return graded;
    }
    let env = oracle_env(&census[..]);
    let resolved = resolve_project_files(&compile_list(&rows), env);
    let show = || {
        format!(
            "--- A.fsi\n{}--- A.fs\n{}--- B.fs\n{}",
            case.signature, case.seed.implementation, case.seed.reader
        )
    };

    if let Some(signature) = census.first().filter(|c| c.ok) {
        let declared = resolved.file(0).extension_names();
        let index = LineIndex::new(&case.signature);
        for u in signature.uses.iter().filter(|u| {
            u.is_member && u.is_from_definition && (u.is_extension || u.is_csharp_extension)
        }) {
            let (start, end) = u.use_range_bytes(&index);
            let Some(name) = case.signature.get(start..end).and_then(member_name) else {
                continue;
            };
            // A C#-style method is declared static and called on a value.
            let is_static = !u.is_csharp_extension && !u.is_instance;
            graded.declarations += 1;
            if !declared.may_have(&name, is_static) {
                graded.violations.push(format!(
                    "{}: FCS declares extension `{name}` (static: {is_static}) at {start} of the \
                     signature, which its names miss\n{}",
                    case.label,
                    show()
                ));
            }
        }
    }

    if let Some(reader) = census.get(2).filter(|c| c.ok) {
        let index = LineIndex::new(&case.seed.reader);
        for u in reader
            .uses
            .iter()
            .filter(|u| u.is_member && u.is_extension && !u.is_from_definition)
        {
            let (start, end) = u.use_range_bytes(&index);
            let Some(text) = case.seed.reader.get(start..end) else {
                continue;
            };
            let Some(name) = member_name(text) else {
                continue;
            };
            let is_static = !u.is_instance;
            graded.calls += 1;
            let declined = borzoi_sema::test_support::extension_gate_decline(
                resolved.file(2),
                env,
                &name,
                is_static,
            )
            .is_some();
            if !declined {
                graded.violations.push(format!(
                    "{}: FCS binds the reader's `{text}` at {start} to an extension `{name}` \
                     (static: {is_static}), which the gate lets stand\n{}",
                    case.label,
                    show()
                ));
            }
        }
    }
    graded
}

/// Grade every signature case, and assert the claim holds on each, that
/// each clean seed grades what [`SIG_CLEAN_GRADES`] pins, and that some
/// perturbed, recovered signatures still leave a graded reader call and a
/// graded declaration.
fn check_signatures(cases: &[SigCase<'_>]) {
    let mut graded = par_map(cases.len(), |k| grade_sig(&cases[k]));
    for (case, g) in cases.iter().zip(graded.iter_mut()) {
        if let Some(seed) = case.label.strip_suffix("/clean") {
            let pinned = SIG_CLEAN_GRADES
                .iter()
                .find(|(name, _, _)| *name == seed)
                .map(|&(_, calls, declarations)| (calls, declarations));
            if pinned != Some((g.calls, g.declarations)) {
                g.violations.push(format!(
                    "{}: {} reader calls and {} declarations graded, pinned {pinned:?}",
                    case.label, g.calls, g.declarations
                ));
            }
        }
    }
    let recovered = graded.iter().filter(|g| g.recovered).count();
    let perturbed_and_recovered =
        |g: &&SigGraded, case: &SigCase<'_>| g.recovered && !case.label.ends_with("/clean");
    let recovered_calls = graded
        .iter()
        .zip(cases)
        .filter(|(g, case)| perturbed_and_recovered(g, case) && g.calls > 0)
        .count();
    let recovered_declarations = graded
        .iter()
        .zip(cases)
        .filter(|(g, case)| perturbed_and_recovered(g, case) && g.declarations > 0)
        .count();
    let calls: usize = graded.iter().map(|g| g.calls).sum();
    let declarations: usize = graded.iter().map(|g| g.declarations).sum();
    let violations: Vec<String> = graded.into_iter().flat_map(|g| g.violations).collect();
    eprintln!(
        "{} signature cases ({recovered} recovered; {recovered_calls} of them with a graded \
         reader call, {recovered_declarations} with a graded declaration): {calls} reader calls \
         and {declarations} declarations graded, {} violations",
        cases.len(),
        violations.len()
    );
    report(&violations);
    assert!(
        recovered_calls > 0,
        "no recovered signature leaves a graded reader call"
    );
    assert!(
        recovered_declarations > 0,
        "no recovered signature leaves a graded declaration"
    );
}

/// A damaged signature's extensions after every signature seed unperturbed
/// and a fixed sample of its perturbations.
#[test]
fn sampled_signatures() {
    let seeds = sig_seeds();
    let cases = sig_cases(&seeds);
    let stride = (cases.len() as u64 / SAMPLE).max(1);
    let sample: Vec<SigCase<'_>> = cases
        .into_iter()
        .filter(|c| c.label.ends_with("/clean") || fnv(&c.label).is_multiple_of(stride))
        .collect();
    check_signatures(&sample);
}

#[test]
#[ignore = "every perturbation of every signature seed: a pre-push gate"]
fn full_sweep_signatures() {
    let seeds = sig_seeds();
    check_signatures(&sig_cases(&seeds));
}

/// The names a token may contribute to a gate query: its text, unquoted and
/// compiled, and each accessor spelling of it.
fn token_names(text: &str) -> Vec<String> {
    let unquoted = text
        .strip_prefix("``")
        .and_then(|t| t.strip_suffix("``"))
        .unwrap_or(text);
    let mut names = vec![unquoted.to_string(), compile_op_name(text).into_owned()];
    names.extend(ACCESSOR_PREFIXES.iter().map(|p| format!("{p}{unquoted}")));
    if text == "(*)" {
        names.push("op_Multiply".into());
    }
    if text == ".." {
        names.push("op_RangeStep".into());
    }
    names
}

/// Property 3: deleting a token of a clean seed, where the parser then
/// recovers, keeps every decline the clean seed's gate made, but for the
/// names the deleted token and its neighbours spell (the deletion may join
/// them) and for a deleted [`DECLARING_TOKENS`] keyword's declaration.
#[test]
fn deleting_a_token_keeps_every_decline() {
    let mut violations = Vec::new();
    let mut checked = 0usize;
    for seed in seeds() {
        let clean = Resolved::of(&seed.source, full_bcl_env());
        if clean.recovered {
            eprintln!(
                "{}: our parser recovers from the seed itself: {:?}",
                seed.name,
                parse(&seed.source).errors
            );
            continue;
        }
        let tokens = significant_tokens(&seed.source);
        let spelled: BTreeSet<String> = tokens
            .iter()
            .flat_map(|(_, text)| token_names(text))
            .collect();
        let declined: Vec<(&String, bool)> = spelled
            .iter()
            .flat_map(|name| [(name, false), (name, true)])
            .filter(|&(name, is_static)| clean.declines(name, is_static))
            .collect();
        for (k, (range, text)) in tokens.iter().enumerate() {
            if DECLARING_TOKENS.contains(&text.as_str()) {
                continue;
            }
            let damaged = Perturbation::Delete.apply(&seed.source, *range);
            let resolved = Resolved::of(&damaged, full_bcl_env());
            if !resolved.recovered {
                // A different program, not a damaged one.
                continue;
            }
            // The deleted token's names, and its neighbours' when the
            // deletion joins them into one token (`Shout(i` to `Shouti`),
            // renaming both.
            let mut own: HashSet<String> = token_names(text).into_iter().collect();
            for neighbour in [k.checked_sub(1), Some(k + 1)].into_iter().flatten() {
                if let Some((_, t)) = tokens.get(neighbour) {
                    own.extend(token_names(t));
                }
            }
            for &(name, is_static) in &declined {
                if own.contains(name) {
                    continue;
                }
                checked += 1;
                if !resolved.declines(name, is_static) {
                    violations.push(format!(
                        "{}: deleting `{text}` at {} lets `{name}` (static: {is_static}) \
                         stand\n{damaged}",
                        seed.name,
                        u32::from(range.start()),
                    ));
                }
            }
        }
    }
    eprintln!(
        "{checked} declines checked, {} violations",
        violations.len()
    );
    assert!(checked > 1000, "only {checked} declines checked");
    report(&violations);
}
