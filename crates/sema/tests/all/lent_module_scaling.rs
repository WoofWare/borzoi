//! The cost of modules that a project module that may open itself lends
//! (`LentModules`), grown one count at a time and two at a time.
//!
//! A generated project: a first file of lenders, each `[<AutoOpen>]` with
//! more attributes, nested in wrapper modules, each lending modules that
//! declare names and hold modules with attributes of their own; then later
//! files, each with uses of the lent modules' names (`Lent0.n0`), which reach
//! the check of lent modules. Each of [`Counts`]'s counts, and each pair of
//! them, grows [`FACTOR`]-fold. What the lent modules cost must grow no
//! more than the source it reads does, measured past a twin so the walk's
//! costs of its own don't count, and apart: building the table (resolving
//! the lenders' file, past a twin whose lenders aren't `[<AutoOpen>]`, so
//! build none) and looking names up in it (resolving the whole project,
//! past a twin whose lenders lend other names, so build the same tables),
//! and the whole project past the plain twin as well, so a cost the two
//! with tables share (a table copied into each later file) shows too.
//! In allocations and in the bytes the result holds, counted everywhere,
//! and in the work the lent modules count (`lent_module_work`: elements
//! scanned and names merged, tables asked), the same on every machine.

use std::path::PathBuf;

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_oracle_harness::alloc_limit;
use borzoi_oracle_harness::stack_probe;
use borzoi_sema::test_support::lent_module_work;
use borzoi_sema::{
    AssemblyEnv, DeclineCause, ProjectFile, SourceFile, SyntaxRecovery, WALK_STACK_BYTES,
    qualified_names, resolve_project_files,
};

/// How much each count, and each pair, grows.
const FACTOR: usize = 8;

/// The most a measure past its twin's may grow past the source's growth.
const MAX_RATIO: f64 = 1.5;

/// The work counted may grow by this at any size, past [`MAX_RATIO`].
const WORK_SLACK: f64 = 64.0;

/// What a measure past its twin's may grow by at any size, past
/// [`MAX_RATIO`].
const SLACK: f64 = 2_000.0;

/// The generated project's counts.
#[derive(Clone, Copy, Debug)]
struct Counts {
    /// Lenders: `[<AutoOpen>] module L<i>`.
    lenders: usize,
    /// Attributes on each lender besides `[<AutoOpen>]`.
    attributes: usize,
    /// Modules each lender lends: `module Lent<j>`.
    modules: usize,
    /// Names each lent module declares: `let n<k>`.
    names: usize,
    /// Modules with an attribute in each lent module.
    attributed: usize,
    /// Wrapper modules around each lender.
    depth: usize,
    /// Uses in each later file.
    uses: usize,
    /// Later files.
    files: usize,
}

/// The project a measure is compared with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Twin {
    /// The project itself.
    None,
    /// No lender is `[<AutoOpen>]`, so no table is built: what building the
    /// table costs.
    Plain,
    /// The lenders lend `Kept<j>`, which no use names: the same tables, so
    /// what the uses' lookups cost.
    Kept,
}

/// The names of [`Counts`]'s counts, in order.
const COUNT_NAMES: [&str; 8] = [
    "lenders",
    "attributes",
    "modules",
    "names",
    "attributed",
    "depth",
    "uses",
    "files",
];

impl Counts {
    const BASE: Counts = Counts {
        lenders: 4,
        attributes: 2,
        modules: 4,
        names: 8,
        attributed: 2,
        depth: 2,
        uses: 8,
        files: 4,
    };

    fn count_mut(&mut self, i: usize) -> &mut usize {
        match i {
            0 => &mut self.lenders,
            1 => &mut self.attributes,
            2 => &mut self.modules,
            3 => &mut self.names,
            4 => &mut self.attributed,
            5 => &mut self.depth,
            6 => &mut self.uses,
            _ => &mut self.files,
        }
    }

    /// These counts with the counts `grown` multiplied by [`FACTOR`].
    fn grown(mut self, grown: &[usize]) -> Counts {
        for &i in grown {
            *self.count_mut(i) *= FACTOR;
        }
        self
    }

    /// The lent module `{lent}{j}`, at `indent`.
    fn lent_module(&self, indent: &str, lent: &str, j: usize) -> String {
        let mut out = format!("{indent}    module {lent}{j} =\n");
        for k in 0..self.names {
            out.push_str(&format!("{indent}        let n{k} = {k}\n"));
        }
        for c in 0..self.attributed {
            out.push_str(&format!(
                "{indent}        [<AutoOpen>]\n{indent}        module C{c} =\n{indent}            let c = {c}\n"
            ));
        }
        out
    }

    /// The bytes of the project's lent modules: what building the table reads.
    fn lent_bytes(&self) -> usize {
        let indent = "    ".repeat(self.depth);
        (0..self.modules)
            .map(|j| self.lent_module(&indent, "Lent", j).len())
            .sum::<usize>()
            * self.lenders
    }

    /// The project's files, `(path, source)`, the lenders' first.
    fn project(&self, twin: Twin) -> Vec<(String, String)> {
        let lent = if twin == Twin::Kept { "Kept" } else { "Lent" };
        let mut lib = String::from("namespace N\n\n");
        for i in 0..self.lenders {
            let mut indent = String::new();
            for d in 0..self.depth {
                lib.push_str(&format!("{indent}module W{i}x{d} =\n"));
                indent.push_str("    ");
            }
            if twin != Twin::Plain {
                lib.push_str(&format!("{indent}[<AutoOpen>]\n"));
            }
            for a in 0..self.attributes {
                lib.push_str(&format!("{indent}[<System.Obsolete(\"{a}\")>]\n"));
            }
            lib.push_str(&format!("{indent}module L{i} =\n"));
            for j in 0..self.modules {
                lib.push_str(&self.lent_module(&indent, lent, j));
            }
            lib.push_str(&format!("{indent}    let l = {i}\n"));
        }
        let mut out = vec![("/probe/Lib.fs".to_string(), lib)];
        for f in 0..self.files {
            let mut src = format!("namespace Use{f}\n\nopen N\n\nmodule P =\n");
            for u in 0..self.uses {
                src.push_str(&format!(
                    "    let u{u} = Lent{}.n{}\n",
                    u % self.modules,
                    u % self.names
                ));
            }
            out.push((format!("/probe/Use{f}.fs"), src));
        }
        out
    }
}

/// The files of `project`, parsed; each must parse cleanly.
fn project_files(project: &[(String, String)]) -> Vec<ProjectFile> {
    let parsed: Vec<_> = project
        .iter()
        .map(|(path, src)| {
            let p = parse(src);
            assert!(p.errors.is_empty(), "{path} doesn't parse: {:?}", p.errors);
            p
        })
        .collect();
    let sources: Vec<SourceFile> = parsed
        .iter()
        .map(|p| SourceFile::Impl(ImplFile::cast(p.root.clone()).expect("an implementation file")))
        .collect();
    let paths: Vec<PathBuf> = project
        .iter()
        .map(|(path, _)| PathBuf::from(path))
        .collect();
    let qnofs = qualified_names(&sources, &paths);
    sources
        .into_iter()
        .zip(qnofs)
        .zip(&parsed)
        .map(|((file, qnof), p)| ProjectFile::new(file, qnof, SyntaxRecovery::of(p)))
        .collect()
}

/// What resolving a project costs: allocations, bytes its result holds, and
/// the lent-module work of each kind counted meanwhile
/// ([`lent_module_work`]: building, lookups).
#[derive(Clone, Copy, Debug)]
struct Cost {
    allocations: f64,
    bytes: f64,
    work: [f64; 2],
}

fn cost(project: &[(String, String)]) -> Cost {
    let files = project_files(project);
    let env = AssemblyEnv::default();
    let base = alloc_limit::live_bytes();
    let allocations = alloc_limit::allocations();
    let work = lent_module_work();
    let resolved = resolve_project_files(&files, &env);
    let after = lent_module_work();
    let cost = Cost {
        allocations: (alloc_limit::allocations() - allocations) as f64,
        bytes: alloc_limit::live_bytes().saturating_sub(base) as f64,
        work: [0, 1].map(|i| (after[i] - work[i]) as f64),
    };
    drop(resolved);
    cost
}

/// Each grown set of counts: every count alone, and every pair.
fn grown_sets() -> Vec<Vec<usize>> {
    let n = COUNT_NAMES.len();
    let mut out: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();
    for i in 0..n {
        for j in i + 1..n {
            out.push(vec![i, j]);
        }
    }
    out
}

/// The [`cost_child`] entry's path, for [`run_case`](stack_probe::run_case).
const COST_CHILD: &str = "lent_module_scaling::cost_child";

/// The variable whose presence asks a child to run [`cost_child`].
const COST_CASE_VAR: &str = "BORZOI_SEMA_LENT_MODULE_COST_CASE";

/// Child entry: for every grown set, the bytes of the lenders' file and of
/// the files of uses, the [`Cost`] of building (the lenders' file, and the
/// plain twin's) and of the whole project (and the kept and plain twins'),
/// for the
/// short and long project and of their twins, alone in its process so no
/// other test's allocations reach the counters. Reported as one entry per
/// set, joined by `;`.
#[test]
#[ignore = "child-process entry for lent_module_scaling"]
fn cost_child() {
    let Some(case) = stack_probe::requested_case(COST_CASE_VAR) else {
        return;
    };
    if case == "expression" {
        stack_probe::report(&expression_work());
        return;
    }
    let facts = stack_probe::on_stack(WALK_STACK_BYTES, || {
        grown_sets()
            .into_iter()
            .map(|grown| {
                let mut fields = vec![
                    grown
                        .iter()
                        .map(|i| i.to_string())
                        .collect::<Vec<_>>()
                        .join(","),
                ];
                for counts in [Counts::BASE, Counts::BASE.grown(&grown)] {
                    // Each measure's work is of its part's kind.
                    let spell = |c: &Cost, kind: usize| {
                        format!("{} {} {}", c.allocations, c.bytes, c.work[kind])
                    };
                    let project = counts.project(Twin::None);
                    let lib = project[0].1.len();
                    let uses: usize = project[1..].iter().map(|(_, s)| s.len()).sum();
                    // A first run fills what the process keeps between runs,
                    // which the next would find full.
                    let _ = cost(&project);
                    // Building: the lenders' file alone, against the plain
                    // twin's. Lookups: the whole project, against the kept
                    // twin's.
                    let measures = [
                        cost(&project[..1]),
                        cost(&counts.project(Twin::Plain)[..1]),
                        cost(&project),
                        cost(&counts.project(Twin::Kept)),
                        cost(&counts.project(Twin::Plain)),
                    ];
                    let spelled: Vec<String> = measures
                        .iter()
                        .enumerate()
                        .map(|(i, c)| spell(c, usize::from(i >= 2)))
                        .collect();
                    fields.push(format!(
                        "{lib} {uses} {} {}",
                        spelled.join(" "),
                        counts.lent_bytes()
                    ));
                }
                fields.join("|")
            })
            .collect::<Vec<_>>()
            .join(";")
    });
    stack_probe::report(&facts);
}

/// Every count of the generated project, and every pair, grown eightfold:
/// what the lent modules cost grows no more than the source does.
#[test]
fn lent_modules_cost_what_their_source_does() {
    let facts = match stack_probe::run_case(COST_CHILD, COST_CASE_VAR, "all") {
        stack_probe::Outcome::Survived(facts) => facts,
        stack_probe::Outcome::Overflowed => panic!("the lent-module cost probe overflowed"),
    };
    let mut failures = Vec::new();
    for entry in facts.split(';').filter(|e| !e.is_empty()) {
        let fields: Vec<&str> = entry.split('|').collect();
        let grown: Vec<&str> = fields[0]
            .split(',')
            .map(|i| COUNT_NAMES[i.parse::<usize>().expect("a count's index")])
            .collect();
        let parse =
            |f: &str| -> Vec<f64> { f.split(' ').map(|x| x.parse().expect("a number")).collect() };
        let [short, long] = [1, 2].map(|i| parse(fields[i]));
        let lib = long[0] / short[0];
        let uses = long[1] / short[1];
        // Building reads the lenders' file; lookups read the table it built
        // and the files of uses.
        // Building reads the lent modules; the rest of its work grows with
        // the lenders' file.
        let lent = long[17] / short[17];
        // Each part: its measure, its twin's, and the source it reads. The
        // whole project past the plain twin, which builds no table, holds
        // what the kept twin shares with it (a table copied into each later
        // file, say); its work is the lookups', counted already.
        for (part, offset, twin_offset, source) in [
            ("building", 2, 5, lib.max(lent)),
            ("lookups", 8, 11, lib.max(uses)),
            ("whole", 8, 14, lib.max(uses).max(lent)),
        ] {
            for (m, what) in [(0, "allocations"), (1, "retained bytes"), (2, "work")] {
                if part == "whole" && m == 2 {
                    continue;
                }
                let (i, twin) = (offset + m, twin_offset + m);
                // The work counted is the lent modules' alone: it grows no
                // more than the source, with no twin to set off.
                if m == 2 {
                    println!(
                        "{:22} {part:9} {what:14} {} -> {}, source x{source:.1}",
                        grown.join("+"),
                        short[i],
                        long[i]
                    );
                    if long[i] > short[i] * source * MAX_RATIO + WORK_SLACK {
                        failures.push(format!(
                            "{}: {part}, {what} grew {} -> {}, the source {source:.1}x",
                            grown.join("+"),
                            short[i],
                            long[i]
                        ));
                    }
                    continue;
                }
                // What the lent modules cost: the project's cost past its
                // twin's.
                let excess = [short[i] - short[twin], long[i] - long[twin]];
                println!(
                    "{:22} {part:9} {what:14} past the twin {} -> {}, source x{source:.1}",
                    grown.join("+"),
                    excess[0],
                    excess[1]
                );
                if excess[1] > excess[0].max(0.0) * source * MAX_RATIO + SLACK {
                    failures.push(format!(
                        "{}: {part}, {what} past the twin grew {} -> {}, the source {source:.1}x",
                        grown.join("+"),
                        excess[0],
                        excess[1]
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The generated uses reach the check of lent modules: each declines there.
#[test]
fn the_generated_uses_reach_the_check() {
    let counts = Counts::BASE;
    let files = project_files(&counts.project(Twin::None));
    let resolved = resolve_project_files(&files, &AssemblyEnv::default());
    for f in 1..files.len() {
        let declined = resolved
            .file(f)
            .decline_sites()
            .filter(|(_, site)| site.cause == DeclineCause::ProjectAutoOpenShadow)
            .count();
        assert!(
            declined >= counts.uses,
            "file {f}: {declined} of {} uses declined at the check",
            counts.uses
        );
    }
}

/// The lent-module building work (`lent_module_work`) of resolving a file
/// of one array expression of `n` elements and no module that opens itself.
fn work_of_one_expression(n: usize) -> u64 {
    let elements: Vec<String> = (0..n).map(|i| i.to_string()).collect();
    let project = vec![(
        "/probe/Big.fs".to_string(),
        format!("module Big\n\nlet a = [| {} |]\n", elements.join("; ")),
    )];
    let files = project_files(&project);
    let before = lent_module_work()[0];
    drop(resolve_project_files(&files, &AssemblyEnv::default()));
    lent_module_work()[0] - before
}

/// [`cost_child`]'s `expression` case: the work for 10 elements and for
/// 10,000.
fn expression_work() -> String {
    stack_probe::on_stack(WALK_STACK_BYTES, || {
        format!(
            "{} {}",
            work_of_one_expression(10),
            work_of_one_expression(10_000)
        )
    })
}

/// Looking for the modules that may lend reads a file's module declarations
/// only, so a file of one huge expression costs it what a small one does.
#[test]
fn a_huge_expression_costs_the_search_for_lenders_nothing() {
    let facts = match stack_probe::run_case(COST_CHILD, COST_CASE_VAR, "expression") {
        stack_probe::Outcome::Survived(facts) => facts,
        stack_probe::Outcome::Overflowed => panic!("the expression probe overflowed"),
    };
    let work: Vec<u64> = facts
        .split(' ')
        .map(|w| w.parse().expect("a count"))
        .collect();
    assert_eq!(
        work[0], work[1],
        "the search's work for 10 elements and for 10,000"
    );
}
