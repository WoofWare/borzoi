//! How the model of F#'s name environment reads a path
//! ([`name_env::lookup`](crate::name_env::lookup)) held to what F# makes of it.
//!
//! The projects are those of [`projects`](crate::name_env::projects), with lines
//! that each read a path of one to five contested names in an expression, a
//! pattern or a type. Many of the paths lead nowhere. For each name of a path, F#
//! has to have recorded what the model says that it is, and nothing where the
//! model says that the path leads nowhere.

use std::collections::BTreeMap;

use borzoi_oracle_harness::par_map::par_map;

use crate::common::name_tables::Place;
use crate::common::{DeclSite, env_usize_or};
use crate::name_env::declared::{Kind, Name};
use crate::name_env::lookup::{Meaning, Position, look_up};
use crate::name_env::projects::{Checked, Forms, PROBES, check, project, whole_text};
use crate::name_env::walk::GLOBAL;

/// A path in the text of a file.
struct Path<'a> {
    names: Vec<&'a str>,
    /// Where the first begins.
    start: usize,
    position: Position,
}

/// The path that a line reads, if it's one of [`PROBES`].
fn path_in(line: &str, start: usize) -> Option<Path<'_>> {
    let probe = PROBES
        .iter()
        .position(|p| line.trim_start().starts_with(p))?;
    let before = ["ignore (", "with ", "(q: "][probe];
    let at = line.find(before)? + before.len();
    let rest = &line[at..];
    let end = rest.find(|c: char| !c.is_alphanumeric() && c != '.')?;
    let arguments = match rest[end..].split_once('>') {
        Some((inside, _)) if inside.starts_with('<') => inside.split(',').count(),
        _ => 0,
    };
    Some(Path {
        names: rest[..end].split('.').collect(),
        start: start + at,
        position: [
            Position::Expression,
            Position::Pattern,
            Position::Type(arguments),
        ][probe],
    })
}

/// Where F# may say that what the name means is declared.
fn places(meaning: &Meaning, name: &str) -> Vec<Place> {
    let part = |named: &crate::name_env::declared::Named| {
        (*named.name == *name).then(|| named.place.clone())
    };
    match meaning {
        Meaning::On(e) | Meaning::Type(e) | Meaning::Exception(e) => vec![e.place.clone()],
        // F# may say what the constructor is of, and not what else it's called.
        Meaning::Constructor(e) => {
            let mut places = vec![e.place.clone()];
            let mut at = e.clone();
            while let Kind::Abbreviation(of) = &*at.clone().kind.borrow() {
                places.push(of.place.clone());
                at = of.clone();
            }
            places
        }
        Meaning::Value(v) | Meaning::ActivePatternCase(v) => vec![v.place.clone()],
        Meaning::UnionCase(e) => e.cases.borrow().iter().filter_map(part).collect(),
        Meaning::Field(e) => e.fields().filter_map(part).collect(),
        Meaning::ActivePatternResult | Meaning::New => Vec::new(),
    }
}

/// Whether what a path leads to may stand there. F# records nothing of what may
/// not stand in a pattern, and reports it: something that isn't a pattern, or a
/// path that goes on past one.
fn may_stand(meaning: &Meaning, position: Position, last: bool) -> bool {
    let in_pattern = match meaning {
        Meaning::On(_) => return true,
        Meaning::Constructor(_) | Meaning::Type(_) => false,
        Meaning::Value(value) => value.literal,
        Meaning::Field(of) => !of.enum_cases.is_empty(),
        _ => true,
    };
    position != Position::Pattern || in_pattern && last
}

const AGREES: &str = "agree";
/// The name agrees, and one after it isn't known.
const BEFORE_UNKNOWN: &str = "agree, before one that isn't known";
const NOT_KNOWN: &str = "aren't known";
const NO_RECORD: &str = "may not stand there, and have no record";
const NOWHERE: &str = "lead nowhere";

/// How many names came to what, by the position of their path.
#[derive(Default, Debug, Clone)]
struct Counts(BTreeMap<(&'static str, &'static str), usize>);

impl Counts {
    fn of(&self, came: &str) -> usize {
        self.0
            .iter()
            .filter(|((_, c), _)| *c == came)
            .map(|(_, n)| n)
            .sum()
    }
}

/// Compare every path of the file: what differs, and how each name did.
fn compare(file: &Checked, counts: &mut Counts) -> Option<String> {
    let mut start = 0;
    let mut different = None;
    for (number, line) in file.text.split_inclusive('\n').enumerate() {
        let line_number = u32::try_from(number + 1).unwrap();
        if let Some(path) = path_in(line, start) {
            let names: Vec<Name> = path
                .names
                .iter()
                .map(|n| Name::from(if *n == "global" { GLOBAL } else { n }))
                .collect();
            let answer = look_up(file.environment(path.start), &names, path.position);
            let global = usize::from(names[0].as_ref() == GLOBAL);
            let kind = match path.position {
                Position::Expression => "expression",
                Position::Pattern => "pattern",
                Position::Type(_) => "type",
            };
            let failed = file.theirs.error_lines.contains(&line_number);
            let whole_end = path.start + path.names.join(".").len();
            let leads = file.theirs.uses.uses.iter().any(|u| u.end == whole_end);
            let mut at = path.start + if global == 1 { "global.".len() } else { 0 };
            for (i, name) in path.names[global..].iter().enumerate() {
                let end = at + name.len();
                // F# has the last name's record over the whole path.
                let theirs: Vec<_> = file
                    .theirs
                    .uses
                    .uses
                    .iter()
                    .filter(|u| u.end == end && [at, path.start].contains(&u.start))
                    .collect();
                let last = i + 1 == path.names.len() - global;
                let used = answer.used() == Some(i + 1);
                let agrees = if answer.is_known() {
                    AGREES
                } else {
                    BEFORE_UNKNOWN
                };
                let came = match answer.name(i) {
                    Err(_) => NOT_KNOWN,
                    Ok(Some(meaning)) => {
                        let ours = places(meaning, name);
                        let namespace = matches!(meaning, Meaning::On(e) if matches!(*e.kind.borrow(), Kind::Namespace));
                        // A tuple's constructor is a library's.
                        let of_tuple =
                            matches!(meaning, Meaning::Constructor(e) if e.is_of_tuple());
                        let is = |u: &&crate::common::NormalisedProjectUse| {
                            // A namespace may be declared in many places.
                            let same = namespace && u.kind.as_deref() == Some("namespace");
                            let same = same || of_tuple && u.decl.is_none();
                            let here = |d: &DeclSite| ours.iter().any(|p| p.is(d));
                            same || u.decl.as_ref().is_some_and(here)
                        };
                        match (&theirs[..], meaning) {
                            ([], Meaning::ActivePatternResult) => NO_RECORD,
                            ([_, ..], Meaning::New)
                                if theirs.iter().all(|u| u.is_from_definition) =>
                            {
                                agrees
                            }
                            (all, _) if all.iter().any(is) => agrees,
                            ([], _) if failed && !may_stand(meaning, path.position, last) => {
                                NO_RECORD
                            }
                            // It would be that if the path led anywhere.
                            _ if failed && !answer.is_known() && !leads => NOWHERE,
                            _ => "WRONG",
                        }
                    }
                    // The rest of the path are members, or the path leads nowhere.
                    // F# records the modules that it tried all the same.
                    Ok(None)
                        if answer.is_known()
                            && failed
                            && theirs.iter().all(|u| {
                                matches!(u.kind.as_deref(), Some("module" | "namespace"))
                            }) =>
                    {
                        NOWHERE
                    }
                    Ok(None) if theirs.is_empty() || answer.used().is_some() && !used => NOWHERE,
                    Ok(None) => "WRONG nowhere",
                };
                *counts.0.entry((kind, came)).or_default() += 1;
                if came.starts_with("WRONG") && different.is_none() {
                    let theirs: Vec<_> = theirs
                        .iter()
                        .map(|u| (&u.kind, &u.full_name, u.decl.as_ref().map(|d| d.start)))
                        .collect();
                    let name_in_file = file.path.file_name().unwrap().to_string_lossy();
                    different = Some(format!(
                        "{came} {name_in_file}:{line_number} name {i} `{name}` of `{}`\n  F#   {theirs:?} (error: {failed})\n  ours {:?}",
                        line.trim(),
                        answer
                            .name(i)
                            .map(|m| m.map(|m| (kind_of(m), places(m, name))))
                    ));
                }
                at = end + 1;
            }
        }
        start += line.len();
    }
    different
}

fn kind_of(meaning: &Meaning) -> String {
    let debug = format!("{meaning:?}");
    debug.split('(').next().unwrap().to_owned()
}

/// Compare the paths of `seeds` random projects, side by side, and fail at any
/// difference.
fn compare_projects(label: &str, seeds: usize, unfollowed: bool) -> Counts {
    let forms = Forms {
        unfollowed,
        paths: true,
    };
    let outcomes = par_map(seeds, |seed| {
        let files = project(u64::try_from(seed).unwrap(), forms);
        let checked = check(&format!("{label}_{seed}"), &files, None)?;
        let mut counts = Counts::default();
        let differences: Vec<String> = checked
            .iter()
            .filter_map(|f| compare(f, &mut counts))
            .collect();
        Some((seed, whole_text(&files), counts, differences))
    });
    let outcomes: Vec<_> = outcomes.into_iter().flatten().collect();
    let mut counts = Counts::default();
    for ((position, came), n) in outcomes.iter().flat_map(|(_, _, c, _)| &c.0) {
        *counts.0.entry((position, came)).or_default() += n;
    }
    eprintln!("{label}: {} of {seeds} projects", outcomes.len());
    for ((position, came), n) in &counts.0 {
        eprintln!("  {position}: {n} {came}");
    }
    let different = || outcomes.iter().filter(|(_, _, _, d)| !d.is_empty());
    if let Some((seed, text, _, all)) = different().min_by_key(|(_, text, _, _)| text.len()) {
        let count = different().count();
        panic!(
            "{count} projects differ. The smallest, of seed {seed}:\n{text}\n{}",
            all[0]
        );
    }
    assert!(
        outcomes.len() * 2 > seeds,
        "F# accepts {} of {seeds} projects",
        outcomes.len()
    );
    counts
}

/// Over random projects, each name of a path is what F# says it is, and none is
/// unknown.
#[test]
fn a_path_means_what_f_sharp_says() {
    let seeds = env_usize_or("BORZOI_NAME_ENV_SEEDS", 200);
    let counts = compare_projects("name_env_paths", seeds, false);
    assert_eq!(counts.of(NOT_KNOWN) + counts.of(BEFORE_UNKNOWN), 0);
    assert!(counts.of(AGREES) > 10 * seeds);
}

/// Beside declarations that the model doesn't follow, what it says of a path is
/// still right; and a name that isn't known leaves those before it known.
#[test]
fn an_end_that_is_not_known_leaves_the_names_before_it() {
    let seeds = env_usize_or("BORZOI_NAME_ENV_SEEDS", 100);
    let counts = compare_projects("name_env_path_forms", seeds, true);
    assert!(counts.of(AGREES) > 0 && counts.of(NOT_KNOWN) > 0);
    assert!(counts.of(BEFORE_UNKNOWN) > 0);
}
