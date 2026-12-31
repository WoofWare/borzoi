//! Read a project under each possible set of `#if` symbols, and keep only the
//! answers that every set gives (#1254). A prototype, for measuring.
//!
//! We evaluate a project's file but run none of its targets, so we can't tell
//! whether the build defines a symbol that the SDK may add, such as
//! `NET8_0_OR_GREATER`. The real build has some set of symbols, though, and
//! `Workspace` already tells us every name whose value we know. So we read
//! the project once for each way of setting the names we don't know (each
//! "world"), and an answer that every world gives is the real build's.
//!
//! Only the unknown names that some `#if` reads matter. We find them by
//! parsing: a world that leaves a name unset is refused, and the refusal
//! names it, so we add it and look again, until every world parses. (A name
//! read only inside a region that one world skips is found when another
//! world reads it.)
//!
//! [`measure`] grades each world's answers against FCS under the real build's
//! symbols, and combines them: a use is answered only if every world gives
//! FCS's answer for it. It also checks the argument: the real build's world
//! must be one of ours, and must parse without a refusal.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use borzoi::project_deferral::{FoldOutcome, FoldRefusal};
use borzoi::semantic::ProjectId;
use serde::Serialize;

use crate::{
    ItemOutcome, LoadOptions, LoadedProject, UsesProjectOracle, compare_project_uses,
    corpus_semantic_state, load_lsp_project_assuming, parse_project_uses, workspace_with,
};

/// One way of setting the names that we can't decide.
pub type World = BTreeMap<String, bool>;

/// The worlds of a project, or why there are none to read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Worlds {
    /// Every world parses. `names` are the unknown names that some `#if`
    /// reads; `worlds` sets them in every combination. With no names, there
    /// is one world, the project as it is.
    Found {
        names: Vec<String>,
        worlds: Vec<World>,
    },
    /// More than `limit` worlds.
    TooMany { names: Vec<String>, limit: usize },
    /// The project is refused for a reason other than an unknown name, such
    /// as defines that we can't read at all.
    Refused(String),
}

/// Every assignment of `names`, the all-false one first.
fn assignments(names: &[String]) -> Vec<World> {
    (0..1usize << names.len())
        .map(|bits| {
            names
                .iter()
                .enumerate()
                .map(|(i, name)| (name.clone(), bits & (1 << i) != 0))
                .collect()
        })
        .collect()
}

/// Parse `project` in `world`. Returns the unknown names that a refused file
/// reads, which `world` doesn't set; none if the project parses.
fn unset_names(
    project: &Path,
    options: &LoadOptions,
    world: &World,
) -> Result<Vec<String>, String> {
    let mut workspace = workspace_with(
        options.build_properties.clone(),
        options.hostfxr_helper.clone(),
    )
    .with_assumed_symbols(world.clone());
    let mut semantic = corpus_semantic_state();
    let docs = borzoi::vfs::Vfs::new();
    if semantic
        .parses_for_project(project, &mut workspace, &docs)
        .is_some()
    {
        return Ok(Vec::new());
    }
    let id = ProjectId::new(project);
    match semantic.fold_outcome(&id, workspace.evaluation_id(&id)) {
        FoldOutcome::Refused(FoldRefusal::UndecidedSymbols { names, .. }) => Ok(names.clone()),
        other => Err(format!("refused: {other:?}")),
    }
}

/// Find the unknown names that the project's `#if`s read, by parsing it in
/// each world until every world parses. Stops at `limit` worlds.
pub fn find_worlds(project: &Path, options: &LoadOptions, limit: usize) -> Worlds {
    let mut names: Vec<String> = Vec::new();
    'grow: loop {
        if names.len() >= usize::BITS as usize - 1 || 1usize << names.len() > limit {
            return Worlds::TooMany { names, limit };
        }
        let worlds = assignments(&names);
        for world in &worlds {
            match unset_names(project, options, world) {
                Ok(new) if new.is_empty() => {}
                Ok(new) => {
                    for name in new {
                        if !names.contains(&name) {
                            names.push(name);
                        }
                    }
                    names.sort();
                    continue 'grow;
                }
                Err(why) => return Worlds::Refused(why),
            }
        }
        return Worlds::Found { names, worlds };
    }
}

/// A use that the real world answers rightly and the worlds together don't:
/// the file, the byte range, the name, and each world's grade.
pub type LostUse = (PathBuf, (usize, usize), String, Vec<String>);

/// How one use that FCS reports fared in one world.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grade {
    /// Our answer is FCS's.
    Right,
    /// We answered, and FCS disagrees.
    Wrong,
    /// We gave no answer.
    NoAnswer,
    /// The comparison doesn't grade this use.
    Ungraded,
    /// The world doesn't record this use at all.
    Absent,
}

/// The worse of two grades of one use in one world: a wrong answer over none,
/// and no answer over a right one. A grade beats no grade.
fn worse(a: Grade, b: Grade) -> Grade {
    fn rank(g: Grade) -> u8 {
        match g {
            Grade::Absent => 0,
            Grade::Ungraded => 1,
            Grade::Right => 2,
            Grade::NoAnswer => 3,
            Grade::Wrong => 4,
        }
    }
    if rank(b) > rank(a) { b } else { a }
}

fn grade(outcome: &ItemOutcome) -> Grade {
    match outcome {
        ItemOutcome::Match(..) => Grade::Right,
        ItemOutcome::Divergence(_) => Grade::Wrong,
        ItemOutcome::Deferral { .. } => Grade::NoAnswer,
        _ => Grade::Ungraded,
    }
}

/// Counts of the uses that FCS reports.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub right: usize,
    pub wrong: usize,
    pub no_answer: usize,
}

/// What reading one project in every world gives.
#[derive(Debug, Clone, Serialize)]
pub struct Measurement {
    pub project: PathBuf,
    pub names: Vec<String>,
    pub worlds: usize,
    /// The real build's value of each name.
    pub real_world: World,
    /// Seconds to load (parse and resolve) each world, in the order of
    /// [`Worlds::Found`].
    pub load_seconds: Vec<f64>,
    /// The process's resident memory before the first world and after the
    /// last, in kilobytes (Linux only).
    pub resident_kb: Option<(u64, u64)>,
    /// Our answers in the real build's world: what we'd answer if we were
    /// told the right symbols.
    pub real: Counts,
    /// Answers that every world gives, graded the same way.
    pub combined: Counts,
    /// Uses where every world answers, and every world is wrong. They may
    /// agree (a wrong answer) or not (no answer); the real world is wrong
    /// there either way. [`Self::combined`] counts them as wrong.
    pub every_world_wrong: usize,
    /// Uses where every world gives FCS's answer but the real world doesn't.
    /// The argument says there are none.
    pub combined_right_real_not: usize,
    /// Up to 30 uses that the real world answers rightly and the worlds
    /// together don't: the file, the byte range, the name, and each world's
    /// grade in the order of the worlds.
    pub lost: Vec<LostUse>,
}

/// Why a project wasn't measured.
#[derive(Debug, Clone, Serialize)]
pub enum NotMeasured {
    /// The project's `#if`s read no name that we can't decide: its answers
    /// don't change.
    NoUnknownNames,
    TooMany {
        names: Vec<String>,
        limit: usize,
    },
    Refused(String),
    /// A world failed to load, or FCS failed.
    Failed(String),
    /// FCS reported errors under the real symbols.
    FcsErrors,
}

fn resident_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// Read `project` in every world, grade each world against FCS run with
/// `real_defines` (the real build's `--define`s, without `COMPILED`), and
/// combine the grades.
pub fn measure(
    project: &Path,
    options: &LoadOptions,
    limit: usize,
    real_defines: &BTreeSet<String>,
    oracle: &mut UsesProjectOracle,
) -> Result<Measurement, NotMeasured> {
    let (names, worlds) = match find_worlds(project, options, limit) {
        Worlds::Found { names, .. } if names.is_empty() => return Err(NotMeasured::NoUnknownNames),
        Worlds::Found { names, worlds } => (names, worlds),
        Worlds::TooMany { names, limit } => return Err(NotMeasured::TooMany { names, limit }),
        Worlds::Refused(why) => return Err(NotMeasured::Refused(why)),
    };
    let real_world: World = names
        .iter()
        .map(|name| (name.clone(), real_defines.contains(name)))
        .collect();
    let before = resident_kb();
    let mut loaded: Vec<LoadedProject> = Vec::new();
    let mut load_seconds = Vec::new();
    for world in &worlds {
        let started = Instant::now();
        let project = load_lsp_project_assuming(project, options, world.clone())
            .map_err(|why| NotMeasured::Failed(format!("world {world:?}: {why}")))?;
        load_seconds.push(started.elapsed().as_secs_f64());
        loaded.push(project);
    }
    let after = resident_kb();
    let real_index = worlds
        .iter()
        .position(|w| *w == real_world)
        .expect("every assignment of the names is a world");

    // FCS reads the project under the real build's symbols.
    let mut for_fcs = loaded[real_index].clone();
    for_fcs.define_constants = real_defines.iter().cloned().collect();
    let json = oracle
        .uses_project(&for_fcs)
        .map_err(|err| NotMeasured::Failed(format!("FCS: {err}")))?;
    let sources: Vec<(PathBuf, Arc<str>)> = for_fcs
        .parses
        .paths()
        .iter()
        .cloned()
        .zip(for_fcs.parses.texts().iter().cloned())
        .collect();
    let fcs = parse_project_uses(&json, &sources)
        .map_err(|err| NotMeasured::Failed(format!("FCS output: {err}")))?;

    // One slot per world for each use. A world that records a use twice (a
    // forward and a reverse check, say) keeps the worse grade.
    let mut grades: BTreeMap<(PathBuf, (usize, usize), String), Vec<Grade>> = BTreeMap::new();
    for (index, world) in loaded.iter().enumerate() {
        let comparison = compare_project_uses(world, &fcs);
        if !comparison.fcs_error_files.is_empty() || !comparison.fcs_errors_in_no_file.is_empty() {
            return Err(NotMeasured::FcsErrors);
        }
        for item in comparison.ledger {
            let slots = grades
                .entry((item.file, item.range, item.name))
                .or_insert_with(|| vec![Grade::Absent; loaded.len()]);
            slots[index] = worse(slots[index], grade(&item.outcome));
        }
    }
    let mut measurement = Measurement {
        project: project.to_path_buf(),
        names,
        worlds: worlds.len(),
        real_world,
        load_seconds,
        resident_kb: before.zip(after),
        real: Counts::default(),
        combined: Counts::default(),
        every_world_wrong: 0,
        combined_right_real_not: 0,
        lost: Vec::new(),
    };
    for ((file, range, name), slots) in &grades {
        // A use that a world doesn't record is one it gives no answer for.
        let per_world: Vec<Grade> = slots
            .iter()
            .map(|g| {
                if *g == Grade::Absent {
                    Grade::NoAnswer
                } else {
                    *g
                }
            })
            .collect();
        let real = per_world[real_index];
        match real {
            Grade::Right => measurement.real.right += 1,
            Grade::Wrong => measurement.real.wrong += 1,
            Grade::NoAnswer => measurement.real.no_answer += 1,
            Grade::Ungraded | Grade::Absent => continue,
        }
        if per_world.iter().all(|g| *g == Grade::Right) {
            measurement.combined.right += 1;
            if real != Grade::Right {
                measurement.combined_right_real_not += 1;
            }
        } else if per_world.iter().all(|g| *g == Grade::Wrong) {
            // Counted as wrong, though the worlds may disagree with each other
            // (and so give no answer).
            measurement.every_world_wrong += 1;
            measurement.combined.wrong += 1;
        } else {
            measurement.combined.no_answer += 1;
            if real == Grade::Right && measurement.lost.len() < 30 {
                measurement.lost.push((
                    file.clone(),
                    *range,
                    name.clone(),
                    per_world.iter().map(|g| format!("{g:?}")).collect(),
                ));
            }
        }
    }
    Ok(measurement)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assignments_cover_every_combination_once() {
        let names = vec!["A".to_string(), "B".to_string()];
        let worlds = assignments(&names);
        assert_eq!(worlds.len(), 4);
        let distinct: BTreeSet<_> = worlds.iter().collect();
        assert_eq!(distinct.len(), 4);
        assert!(
            worlds[0].values().all(|v| !v),
            "the all-false world comes first"
        );
    }
}
