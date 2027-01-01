//! What we say of **every contested name at many places of random projects**, as an
//! expression and as a pattern, beside what F# says (#1946, #1113).
//!
//! [`random_projects`](crate::common::random_projects) writes projects in which
//! nearly every declaration takes one of three names. At each place that it offers,
//! a probe uses each of the names bare: `let e () = X`, or `match a with X -> …`.
//! The two kinds of probe go in projects of their own, as a name in a pattern
//! keeps the walk from reading that name as a constructor elsewhere in the file.
//!
//! The three names are in no library, or ([`VOCABULARIES`]) names of FSharp.Core and
//! the BCL, so that the project and its libraries contest them too. F# judges each
//! probe in its check of the project. Where it names a declaration we have to name
//! the same one, or none: by its place in the project, or by its assembly, path,
//! kind and number of type parameters ([`names_exactly`]). Where F# finds nothing, or
//! nothing that this place may see, we may name nothing; and where a pattern declares
//! its name, only that.
//!
//! Each answer of ours that is wrong fails the test unless [`KNOWN_WRONG`] has that very
//! answer, and an entry there that no longer holds fails it too. What came of each probe
//! is pinned in `tests/manifests/random_name_answers.txt`: a letter for each name at each
//! place of a project, and how many there are of each kind.
//!
//! `BORZOI_NAME_ANSWER_SEEDS` asks for another number of projects than [`SEEDS`]. The
//! test then pins nothing, and fails for each wrong answer that isn't known. There are
//! some: the known kinds come up again.

use std::collections::{BTreeMap, BTreeSet};

use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_oracle_harness::par_map::par_map;
use borzoi_sema::Resolution;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::random_projects::{CONTESTED, PROBE, project};
use crate::common::use_grade::{
    FcsVerdict, FileBuilder, Graded, GradedProject, OurVerdict, Site, grade_project,
};
use crate::common::{env_usize_or, full_bcl_env};
use crate::name_env_grid::{names_exactly, normalised, our_target};

/// What the projects' names become: the three contested ones, then `N` and `M`, which
/// only namespaces have.
const VOCABULARIES: [[&str; 5]; 5] = [
    ["X", "Y", "Z", "N", "M"],
    ["Some", "List", "String", "N", "M"],
    ["Ok", "Result", "Map", "Microsoft", "M"],
    ["Failure", "Option", "Random", "System", "Collections"],
    ["None", "Lazy", "Action", "FSharp", "System"],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Position {
    Expression,
    Pattern,
}

impl Position {
    /// The probe of `name`, which declares `own`.
    fn probe(self, own: &str, name: &str) -> String {
        match self {
            Position::Expression => format!("let {own} () = {name}"),
            Position::Pattern => format!("let {own} a = match a with {name} -> 0 | _ -> 1"),
        }
    }
}

/// `text` with the generator's names replaced by those of `names`.
fn renamed(text: &str, names: &[&str; 5]) -> String {
    let [x, y, z] = CONTESTED;
    let of: BTreeMap<&str, &str> = [x, y, z, "N", "M"].into_iter().zip(*names).collect();
    let is_part = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        let word = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
        let (head, tail) = rest.split_at(word);
        out.push_str(of.get(head).unwrap_or(&head));
        let other = tail.find(is_part).unwrap_or(tail.len());
        let (between, next) = tail.split_at(other);
        out.push_str(between);
        rest = next;
    }
    out
}

/// What came of a seed's probes in one position: how often each kind of answer, and
/// those that are wrong, with what F# says and what we do.
struct Answers {
    counts: BTreeMap<String, usize>,
    /// One letter for each probe, in the order of the source, with a space after those
    /// of a place: `r`ight, `d`eclined, or `w`rong.
    letters: String,
    wrong: Vec<String>,
}

fn answers(seed: usize, position: Position) -> Answers {
    let names = &VOCABULARIES[seed % VOCABULARIES.len()];
    let mut sites: Vec<Site> = Vec::new();
    let files = project(u64::try_from(seed).unwrap());
    let files: Vec<(String, String)> = (0..)
        .zip(&files)
        .map(|(index, text)| {
            let mut file = FileBuilder::new(index);
            for line in renamed(text, names).lines() {
                let Some((indentation, number)) = line.split_once(PROBE) else {
                    file.line(line);
                    continue;
                };
                for (i, name) in names.iter().take(CONTESTED.len()).enumerate() {
                    let probe = position.probe(&format!("e{number}_{i}"), name);
                    let label = format!("{seed}/{position:?}/{number}/{name}");
                    file.probe(&format!("{indentation}{probe}"), name, label, &mut sites);
                }
            }
            (format!("F{index}.fs"), file.text)
        })
        .collect();
    let named: Vec<(&str, String)> = files.iter().map(|(n, t)| (n.as_str(), t.clone())).collect();
    let env = full_bcl_env();
    let tag = format!("random_name_answers_{seed}_{position:?}");
    let graded = grade_project(&tag, &named, &sites, &[], env);
    // A name that F# declares, and the walk neither declares nor declines.
    let missed = graded.completeness_failures.iter().enumerate();
    let mut out = Answers {
        counts: BTreeMap::new(),
        letters: String::new(),
        wrong: missed
            .map(|(i, what)| format!("{seed}/{position:?}/missed-{i}: {what}"))
            .collect(),
    };
    for (i, (site, g)) in sites.iter().zip(&graded.sites).enumerate() {
        let theirs = theirs(g);
        let ours = match graded.proj.file(site.file).resolution_at(site.range) {
            None | Some(Resolution::Deferred(_)) => "declined",
            Some(ours) if is_it(&graded, site, g, &theirs, ours) => "right",
            Some(ours) => {
                let ours = match &g.ours {
                    OurVerdict::Committed(file, range) => place(*file, *range),
                    _ => our_target(env, &graded.proj, ours),
                };
                let at = g
                    .record
                    .map(|(file, range)| format!(" at {}", place(file, range)));
                let what = format!("F# {theirs}{}, ours {ours}", at.unwrap_or_default());
                out.wrong.push(format!("{}: {what}", g.label));
                "wrong"
            }
        };
        if i > 0 && i % CONTESTED.len() == 0 {
            out.letters.push(' ');
        }
        out.letters.push_str(&ours[..1]);
        let kind = format!("{position:?}/{theirs}/{ours}");
        *out.counts.entry(kind).or_default() += 1;
    }
    out
}

/// Where a declaration of the project stands: its file, and its place in the text.
fn place(file: usize, range: TextRange) -> String {
    format!("{file}:{}", u32::from(range.start()))
}

/// Whether our answer at a site is what F# says.
fn is_it(graded: &GradedProject, site: &Site, g: &Graded, theirs: &str, ours: Resolution) -> bool {
    let env = full_bcl_env();
    let Some(u) = &g.record_use else {
        return false;
    };
    if theirs == "inaccessible" {
        return false;
    }
    // F# gives every case of an active pattern the place of the whole pattern, so which
    // one it is, only the name says.
    let is_case = u.kind.as_deref() == Some("activepatterncase");
    let def = match graded.proj.item_def(ours) {
        Some((_, def)) => Some(def),
        None => graded.proj.file(site.file).resolved_def(ours),
    };
    let names_it = def.is_none_or(|def| !is_case || def.spelling(env) == u.name);
    let (proj, paths) = (&graded.proj, &graded.paths);
    names_it && names_exactly(env, proj, paths, site.file, ours, &normalised(u))
}

/// What F# has at a site: `nothing`, `inaccessible`, `new` for a pattern that declares
/// the name, or the kind of what it names, and whose. It names something too where it
/// reports that the name may not stand there, as for a delegate's type (FS0800).
fn theirs(g: &Graded) -> String {
    let Some(u) = &g.record_use else {
        return "nothing".to_owned();
    };
    if g.fcs == FcsVerdict::Inaccessible {
        return "inaccessible".to_owned();
    }
    if u.is_from_definition {
        return "new".to_owned();
    }
    let kind = match u.kind.as_deref() {
        _ if u.is_constructor => "constructor",
        Some(kind) => kind,
        None => "other",
    };
    let whose = if u.decl.is_some() { "own" } else { "library's" };
    format!("{whose} {kind}")
}

/// The wrong answers that we know of, by what each comes from: a probe's label, and what
/// F# and we say.
const KNOWN_WRONG: &[(&str, &[&str])] = &[
    (
        "an `[<AutoOpen>] module private` of an earlier file is open in its own namespace (#2534)",
        &[
            "29/Expression/301/None: F# own unioncase at 1:800, ours FSharp.Core:Microsoft.FSharp.Core.Option.None",
            "29/Pattern/301/None: F# own unioncase at 1:1190, ours FSharp.Core:Microsoft.FSharp.Core.Option.None",
            "57/Pattern/207/Ok: F# own activepatterncase at 0:80, ours FSharp.Core:Microsoft.FSharp.Core.Result.Ok",
            "57/Pattern/208/Ok: F# own activepatterncase at 0:80, ours FSharp.Core:Microsoft.FSharp.Core.Result.Ok",
            "57/Pattern/209/Ok: F# own activepatterncase at 0:80, ours FSharp.Core:Microsoft.FSharp.Core.Result.Ok",
            "99/Expression/101/Lazy: F# own member at 0:241, ours 0:57",
            "99/Pattern/101/Action: F# own activepatterncase at 0:154, ours 0:64",
            "99/Pattern/101/Lazy: F# own activepatterncase at 0:154, ours 0:57",
            "99/Pattern/101/None: F# own activepatterncase at 0:154, ours 0:50",
            "99/Pattern/201/Action: F# own activepatterncase at 0:154, ours 0:64",
            "99/Pattern/201/Lazy: F# own activepatterncase at 0:154, ours 0:57",
            "99/Pattern/202/Action: F# own activepatterncase at 0:154, ours 0:64",
            "99/Pattern/202/Lazy: F# own activepatterncase at 0:154, ours 0:57",
            "123/Expression/201/Failure: F# own constructor at 1:574, ours FSharp.Core:Microsoft.FSharp.Core.Operators.Failure",
            "123/Expression/202/Failure: F# own constructor at 1:574, ours FSharp.Core:Microsoft.FSharp.Core.Operators.Failure",
            "123/Expression/301/Failure: F# own constructor at 1:574, ours FSharp.Core:Microsoft.FSharp.Core.Operators.Failure",
            "123/Expression/302/Failure: F# own constructor at 1:574, ours FSharp.Core:Microsoft.FSharp.Core.Operators.Failure",
            "123/Expression/303/Failure: F# own constructor at 1:574, ours FSharp.Core:Microsoft.FSharp.Core.Operators.Failure",
            "123/Expression/304/Failure: F# own constructor at 1:574, ours FSharp.Core:Microsoft.FSharp.Core.Operators.Failure",
            "123/Expression/305/Failure: F# own constructor at 1:574, ours FSharp.Core:Microsoft.FSharp.Core.Operators.Failure",
            "134/Expression/201/Lazy: F# own member at 0:889, ours 0:610",
            "134/Expression/201/None: F# own unioncase at 0:751, ours FSharp.Core:Microsoft.FSharp.Core.Option.None",
            "134/Pattern/201/Lazy: F# own activepatterncase at 0:1117, ours 0:922",
            "134/Pattern/201/None: F# own activepatterncase at 0:1117, ours FSharp.Core:Microsoft.FSharp.Core.Option.None",
            "195/Expression/201/Y: F# own unioncase at 1:63, ours 1:375",
            "195/Expression/202/Y: F# own unioncase at 1:63, ours 1:375",
            "195/Expression/301/Y: F# own unioncase at 1:63, ours 1:375",
            "195/Expression/302/Y: F# own unioncase at 1:63, ours 1:375",
            "195/Expression/303/Y: F# own unioncase at 1:63, ours 1:375",
            "195/Pattern/201/X: F# own unioncase at 1:59, ours 1:605",
            "195/Pattern/201/Y: F# own unioncase at 1:63, ours 1:609",
            "195/Pattern/201/Z: F# own unioncase at 1:67, ours 1:613",
            "195/Pattern/202/X: F# own unioncase at 1:59, ours 1:605",
            "195/Pattern/202/Y: F# own unioncase at 1:63, ours 1:609",
            "195/Pattern/202/Z: F# own unioncase at 1:67, ours 1:613",
            "195/Pattern/301/X: F# own unioncase at 1:59, ours 1:605",
            "195/Pattern/301/Y: F# own unioncase at 1:63, ours 1:609",
            "195/Pattern/301/Z: F# own unioncase at 1:67, ours 1:613",
            "195/Pattern/302/X: F# own unioncase at 1:59, ours 1:605",
            "195/Pattern/302/Y: F# own unioncase at 1:63, ours 1:609",
            "195/Pattern/302/Z: F# own unioncase at 1:67, ours 1:613",
            "195/Pattern/303/X: F# own unioncase at 1:59, ours 1:605",
            "195/Pattern/303/Y: F# own unioncase at 1:63, ours 1:609",
            "195/Pattern/303/Z: F# own unioncase at 1:67, ours 1:613",
        ],
    ),
    (
        "an `open` doesn't see a module that it stands in, and takes an earlier one of the name or none; we take the one around it",
        &[
            "44/Expression/102/Action: F# own member at 1:591, ours 1:174",
            "89/Pattern/103/None: F# own activepatterncase at 1:82, ours 1:759",
            "147/Expression/1/Map: F# own unioncase at 0:402, ours 0:136",
            "147/Expression/1/Ok: F# own unioncase at 0:408, ours 0:168",
            "147/Pattern/1/Map: F# own unioncase at 0:402, ours 0:136",
            "147/Pattern/1/Ok: F# own unioncase at 0:408, ours 0:168",
            "150/Expression/102/Y: F# own unioncase at 1:76, ours 1:363",
        ],
    ),
    (
        "in a file's second part of `namespace global`, what an `[<AutoOpen>]` module of the first has comes before the types of the first",
        &["52/Pattern/104/Ok: F# own type at 1:93, ours 1:33"],
    ),
    (
        "an `open` in a part of `namespace global` holds in the file's later parts too (#2223)",
        &[
            "53/Expression/204/Failure: F# own constructor at 0:1742, ours FSharp.Core:Microsoft.FSharp.Core.Operators.Failure",
        ],
    ),
    (
        "of a namespace's two types of the name the later one is private, and an `open` brings the other one in",
        &["137/Expression/303/Map: F# own constructor at 1:27, ours 3:440"],
    ),
];

/// The projects whose results are pinned.
const SEEDS: usize = 200;

#[test]
fn every_contested_name_is_what_fcs_says() {
    let seeds = env_usize_or("BORZOI_NAME_ANSWER_SEEDS", SEEDS);
    let all = par_map(2 * seeds, |i| {
        let position = [Position::Expression, Position::Pattern][i % 2];
        (
            format!("{:03}/{position:?}", i / 2),
            answers(i / 2, position),
        )
    });
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut entries: Vec<(String, String)> = Vec::new();
    let mut wrong: BTreeSet<String> = BTreeSet::new();
    for (project, answers) in all {
        for (kind, n) in answers.counts {
            *counts.entry(kind).or_default() += n;
        }
        entries.push((project, answers.letters));
        wrong.extend(answers.wrong);
    }
    let known: BTreeSet<&str> = KNOWN_WRONG
        .iter()
        .flat_map(|(_, them)| *them)
        .copied()
        .collect();
    let wrong: BTreeSet<&str> = wrong.iter().map(String::as_str).collect();
    let new: Vec<&str> = wrong.difference(&known).copied().collect();
    assert!(
        new.is_empty(),
        "{} wrong answers:\n{}",
        new.len(),
        new.join("\n")
    );
    if seeds != SEEDS {
        return;
    }
    let gone: Vec<_> = known.difference(&wrong).collect();
    assert!(gone.is_empty(), "these are no longer given: {gone:#?}");
    entries.extend(counts.into_iter().map(|(kind, n)| (kind, n.to_string())));
    let manifest = Manifest::from_keyed(entries).expect("one line for each kind");
    check_manifest(
        "random_name_answers",
        &manifest,
        &regenerate("random_name_answers::"),
    );
}
