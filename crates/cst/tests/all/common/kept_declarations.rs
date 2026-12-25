//! Which module-level declarations a recovery grid's sources keep, held to
//! FCS and to `main`: the grading shared by the grids whose sources are a
//! broken first declaration and the lines after it.
//!
//! * **Clean input is exact.** Where FCS accepts a source, ours is the same
//!   clean tree, by assertion.
//! * **Each graded declaration FCS keeps is ours too**, of the same kind at
//!   the same depth: each it finds in the broken first part, wherever that
//!   starts (FCS ranges an unclosed `begin` from its body), and each line after
//!   it that starts one. The file's module header is never a declaration. One
//!   we lose, or keep as another kind, is pinned in the grid's manifest, and
//!   may be lost only where `main`'s parser loses it too (the grid's base file,
//!   from `tools/cst-grid-base.sh`); where FCS accepts the source, any
//!   difference counts (`docs/parser-recovery-oracle.md`, "What recovery must
//!   match").
//! * **A source FCS rejects that we accept** is pinned too, and may be only
//!   where `main`'s parser accepts it.
//! * **The grid holds sources FCS accepts and sources it rejects.**

use std::collections::BTreeSet;
use std::io::Write as _;

use borzoi_cst::parser::parse;
use borzoi_oracle_harness::manifest::Manifest;

use super::corpus_manifest::{check_manifest, check_no_worse_than_base};
use super::normalised_ast::{normalise_fcs_dump, normalise_parse};
use super::recovery::{Unit, fcs_units, our_units};
use super::{fcs_ast_batch, fcs_parse_had_errors, par_map};

/// A source: a broken first part, then lines that may each start a
/// declaration.
pub struct Source {
    text: String,
    /// Where each line after the first part that is no lone separator starts,
    /// with its text.
    lines: Vec<(usize, &'static str)>,
    /// Where the first part ends.
    tail: usize,
}

impl Source {
    /// `first`, then `lines`, one line each.
    pub fn new(first: &str, lines: &[&'static str]) -> Self {
        let mut text = format!("{first}\n");
        let tail = text.len();
        let mut starts = Vec::new();
        for &line in lines {
            if line != ";" {
                starts.push((text.len(), line));
            }
            text.push_str(line);
            text.push('\n');
        }
        Source {
            text,
            lines: starts,
            tail,
        }
    }

    /// What a declaration that starts at `at` is called, if it is graded.
    fn name(&self, at: usize) -> Option<String> {
        if at < self.tail {
            return Some(format!("the first declaration, at {at}"));
        }
        let line = self.lines.iter().find(|(start, _)| *start == at);
        line.map(|(_, text)| format!("`{text}`"))
    }
}

/// The kind and depth of a unit. A module header has no enclosing scope, and
/// its start is its ordinal, so it is never a declaration.
fn place(unit: &Unit) -> Option<String> {
    let depth = unit.key.scope.len();
    (depth > 0).then(|| format!("{} depth {depth}", unit.key.kind))
}

struct Grade {
    fcs_clean: bool,
    /// For each declaration FCS keeps that we do not keep the same way, and
    /// for a source only we accept: the key `main` is held to, when it is held to it, and the manifest's line.
    lost: Vec<(Option<String>, String)>,
    /// How ours falls short of the clean tree of a source FCS accepts.
    unclean: Option<String>,
}

fn grade(source: &Source) -> Grade {
    let text = &source.text;
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(text.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let fcs_clean = !fcs_parse_had_errors(&json);
    let ours = parse(text);
    let unclean = if fcs_clean && !ours.errors.is_empty() {
        Some(format!("{text:?}: FCS accepts it and we reject it"))
    } else if fcs_clean && normalise_parse(&ours) != normalise_fcs_dump(&json) {
        Some(format!("{text:?}: both accept it, with different trees"))
    } else {
        None
    };
    let units = our_units(&ours);
    let mut lost = Vec::new();
    if !fcs_clean && ours.errors.is_empty() {
        let line = format!("{text:?} | FCS rejects it, and we accept it");
        lost.push((Some(line.clone()), line));
    }
    for unit in fcs_units(&json, text) {
        let at = unit.key.start;
        let (Some(want), Some(name)) = (place(&unit), source.name(at)) else {
            continue;
        };
        let got = units
            .iter()
            .filter(|u| u.key.start == at)
            .find_map(place)
            .unwrap_or("nowhere".to_string());
        if got == want {
            continue;
        }
        let key = format!("{text:?} | {name}: FCS {want}");
        let gone = got.split(' ').next() != want.split(' ').next();
        lost.push((
            (fcs_clean || gone).then(|| key.clone()),
            format!("{key}, ours {got}"),
        ));
    }
    Grade {
        fcs_clean,
        lost,
        unclean,
    }
}

/// Grade `sources`, each text once, as the module docs say, against the
/// manifest and base file of the grid `name`. `least` is a floor on their
/// number, so the grid cannot quietly shrink.
#[track_caller]
pub fn check_kept_declarations(name: &str, sources: Vec<Source>, least: usize, regenerate: &str) {
    let mut seen = BTreeSet::new();
    let sources: Vec<Source> = sources
        .into_iter()
        .filter(|s| seen.insert(s.text.clone()))
        .collect();
    assert!(
        sources.len() >= least,
        "the grid `{name}` shrank to {} sources",
        sources.len()
    );
    let graded = par_map(sources.len(), |i| grade(&sources[i]));
    let fcs_accepted = graded.iter().filter(|g| g.fcs_clean).count();
    let mut held = Vec::new();
    let mut lines = vec![format!("(grid) sources={}", sources.len())];
    let mut unclean = Vec::new();
    for grade in graded {
        for (key, line) in grade.lost {
            held.extend(key);
            lines.push(line);
        }
        unclean.extend(grade.unclean);
    }
    let manifest = Manifest::from_entries(lines).expect("one line per source and declaration");
    check_manifest(name, &manifest, regenerate);
    check_no_worse_than_base(name, &held, &[]);
    // After the base, so that `tools/cst-grid-base.sh` still writes `main`'s
    // when `main`'s parser fails here.
    assert!(
        unclean.is_empty(),
        "{} sources FCS accepts are not ours with FCS's tree:\n{}",
        unclean.len(),
        unclean.join("\n")
    );
    assert!(
        fcs_accepted > 0 && fcs_accepted < sources.len(),
        "FCS accepted {fcs_accepted} of {} sources: the grid `{name}` has degenerated",
        sources.len()
    );
}
