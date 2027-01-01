//! The cost of modules that a project module that may open itself lends
//! (`LentModules`), grown one count at a time and two at a time.
//!
//! A generated project: a first file of lenders, each `[<AutoOpen>]` with
//! more attributes, nested in wrapper modules, each lending modules that
//! declare names and hold modules with attributes of their own; then later
//! files, each with uses of the lent modules' names (`Lent0.n0`), which reach
//! the check of lent modules. Each of [`Counts`]'s counts, and each pair of
//! them, grows [`FACTOR`]-fold. What resolving the project costs past a
//! twin whose lenders lend other names (`Kept0`), which is what the lent
//! modules cost, must grow no more than the source does, so the walk's
//! costs of its own don't count: in allocations and in the bytes the result
//! holds, counted everywhere, and in instructions where the platform counts
//! them (macOS).

use std::path::PathBuf;

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile};
use borzoi_oracle_harness::alloc_limit;
use borzoi_oracle_harness::instructions::process_instructions;
use borzoi_oracle_harness::stack_probe;
use borzoi_sema::{
    AssemblyEnv, DeclineCause, ProjectFile, SourceFile, SyntaxRecovery, WALK_STACK_BYTES,
    qualified_names, resolve_project_files,
};

/// How much each count, and each pair, grows.
const FACTOR: usize = 8;

/// The most a measure past its twin's may grow past the source's growth.
const MAX_RATIO: f64 = 1.5;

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

    /// The project's files, `(path, source)`; the lenders lend `Lent<j>`,
    /// or, in the `twin`, `Kept<j>`, which no use names.
    fn project(&self, twin: bool) -> Vec<(String, String)> {
        let lent = if twin { "Kept" } else { "Lent" };
        let mut lib = String::from("namespace N\n\n");
        for i in 0..self.lenders {
            let mut indent = String::new();
            for d in 0..self.depth {
                lib.push_str(&format!("{indent}module W{i}x{d} =\n"));
                indent.push_str("    ");
            }
            lib.push_str(&format!("{indent}[<AutoOpen>]\n"));
            for a in 0..self.attributes {
                lib.push_str(&format!("{indent}[<System.Obsolete(\"{a}\")>]\n"));
            }
            lib.push_str(&format!("{indent}module L{i} =\n"));
            for j in 0..self.modules {
                lib.push_str(&format!("{indent}    module {lent}{j} =\n"));
                for k in 0..self.names {
                    lib.push_str(&format!("{indent}        let n{k} = {k}\n"));
                }
                for c in 0..self.attributed {
                    lib.push_str(&format!(
                        "{indent}        [<AutoOpen>]\n{indent}        module C{c} =\n{indent}            let c = {c}\n"
                    ));
                }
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

/// What resolving a project costs: allocations, bytes its result holds,
/// and instructions where the platform counts them.
#[derive(Clone, Copy, Debug)]
struct Cost {
    allocations: f64,
    bytes: f64,
    instructions: Option<f64>,
}

fn cost(project: &[(String, String)]) -> Cost {
    let files = project_files(project);
    let env = AssemblyEnv::default();
    let base = alloc_limit::live_bytes();
    let allocations = alloc_limit::allocations();
    let instructions = process_instructions();
    let resolved = resolve_project_files(&files, &env);
    let cost = Cost {
        allocations: (alloc_limit::allocations() - allocations) as f64,
        bytes: alloc_limit::live_bytes().saturating_sub(base) as f64,
        instructions: process_instructions()
            .zip(instructions)
            .map(|(after, before)| (after - before) as f64),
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
/// the files of uses, and the [`Cost`] of the
/// short and long project and of their twins, alone in its process so no
/// other test's allocations reach the counters. Reported as one entry per
/// set, joined by `;`.
#[test]
#[ignore = "child-process entry for lent_module_scaling"]
fn cost_child() {
    if stack_probe::requested_case(COST_CASE_VAR).is_none() {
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
                    for twin in [false, true] {
                        let project = counts.project(twin);
                        let lib = project[0].1.len();
                        let uses: usize = project[1..].iter().map(|(_, s)| s.len()).sum();
                        let c = cost(&project);
                        fields.push(format!(
                            "{lib} {} {} {} {uses}",
                            c.allocations,
                            c.bytes,
                            c.instructions.unwrap_or(-1.0)
                        ));
                    }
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
        let [short, short_twin, long, long_twin] = [1, 2, 3, 4].map(|i| parse(fields[i]));
        // The source grows as its larger part does: the lenders' file, or
        // the files of uses.
        let source = (long[0] / short[0]).max(long[4] / short[4]);
        for (m, what) in [
            (1, "allocations"),
            (2, "retained bytes"),
            (3, "instructions"),
        ] {
            if short[m] < 0.0 {
                continue;
            }
            // What the lent modules cost: the project's cost past its
            // twin's.
            let excess = [short[m] - short_twin[m], long[m] - long_twin[m]];
            println!(
                "{:22} {what:14} {} -> {} (twin {} -> {}), past the twin {} -> {}, source x{source:.1}",
                grown.join("+"),
                short[m],
                long[m],
                short_twin[m],
                long_twin[m],
                excess[0],
                excess[1]
            );
            if excess[1] > excess[0].max(0.0) * source * MAX_RATIO + SLACK {
                failures.push(format!(
                    "{}: {what} past the twin grew {} -> {}, the source {source:.1}x",
                    grown.join("+"),
                    excess[0],
                    excess[1]
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The generated uses reach the check of lent modules: each declines there.
#[test]
fn the_generated_uses_reach_the_check() {
    let counts = Counts::BASE;
    let files = project_files(&counts.project(false));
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
