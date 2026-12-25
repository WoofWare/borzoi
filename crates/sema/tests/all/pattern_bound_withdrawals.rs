//! A pattern-bound capital takes answers away, and **adds none**.
//!
//! The walk exports a capitalised name that a module-level pattern binds
//! (`let (X) = …`) as one that no use may commit to, so what the export can
//! rightly do to a use elsewhere is withdraw its answer. This holds the walk to
//! that without an oracle: every program is resolved as it is, and again with the
//! bound name spelled `Q`, which nothing else has and nothing uses. An answer to
//! any use in the first must be the second's.
//!
//! One kind of use does gain an answer, as it would from an ordinary `let`, and no
//! program here has it. A file binds the name by a pattern of its own, then opens a
//! module that exports it, then declares an enum or a class of the name. That type
//! takes the name from what the `open` brought, where alone it leaves the file's own
//! binding undecided.
//!
//! The programs are every ordered choice of up to three [`PLACES`] of one
//! namespace, one of them a pattern's, with the name used in each of [`USES`]. One
//! or two places are crossed with the files they can share and with each of
//! [`LOCALS`]; three take those in turn.

use borzoi_oracle_harness::par_map::par_map;
use borzoi_sema::{Resolution, ResolvedProject, resolve_project_files};

use crate::common::fsharp_core_env;
use crate::resolve_signatures::project;

/// What a file of the namespace can declare of the name `X`. A pattern binds it
/// where it is written `@`. The first word is where it goes, and no program has
/// two of one place: `A`, `B` and `C` are modules, and the others the namespace's
/// own. `~` is one level of indentation.
const PLACES: &[(&str, &str)] = &[
    // A pattern's.
    ("A", "[<AutoOpen>]\nmodule A =\n~let (@) = {| Red = 1 |}\n"),
    (
        "A",
        "[<AutoOpen>]\nmodule A =\n~let (@) = {| Red = 1 |}\n~type U = X\n",
    ),
    (
        "A",
        "[<AutoOpen>]\nmodule A =\n~let (@) = {| Red = 1 |}\n~type V = X | Other\n",
    ),
    (
        "A",
        "[<AutoOpen>]\nmodule A =\n~type X = Red | Blue\n~let @, other = {| Red = 1 |}, 2\n",
    ),
    (
        "A",
        "[<AutoOpen>]\nmodule A =\n~[<AutoOpen>]\n~module Inner =\n~~let (@) = {| Red = 1 |}\n",
    ),
    (
        "A",
        "[<AutoOpen>]\nmodule A =\n~[<Literal>]\n~let (@) = 1\n",
    ),
    (
        "A",
        "[<AutoOpen>]\nmodule A =\n~let (@) = {| Red = 1 |}\n~[<AutoOpen>]\n~type Statics =\n~~static member Anchor = 1\n",
    ),
    ("A", "module A =\n~let (@) = {| Red = 1 |}\n"),
    // Not a pattern's.
    ("B", "[<AutoOpen>]\nmodule B =\n~let X = {| Red = 2 |}\n"),
    ("B", "[<AutoOpen>]\nmodule B =\n~type U = X\n"),
    ("B", "[<AutoOpen>]\nmodule B =\n~type V = X | Other\n"),
    ("B", "[<AutoOpen>]\nmodule B =\n~type X = Red | Blue\n"),
    (
        "B",
        "[<AutoOpen>]\nmodule B =\n~type X () =\n~~static member Red = 2\n",
    ),
    (
        "B",
        "[<AutoOpen>]\nmodule B =\n~let (|X|_|) (v : obj) = None\n",
    ),
    (
        "B",
        "[<AutoOpen>]\nmodule B =\n~type Auto = AutoOpenAttribute\n~[<Auto>]\n~module Inner =\n~~let X = {| Red = 2 |}\n",
    ),
    ("case", "type T = X | Y\n"),
    ("case", "exception X\n"),
    ("possible", "type W = X\n"),
    ("type", "type X = Red | Blue\n"),
    ("type", "type X = Red = 0 | Blue = 1\n"),
    ("type", "type X () =\n~static member Red = 3\n"),
    ("module", "module X =\n~let Red = 3\n"),
];

/// What the file that uses the name declares of it, before its `open N` and
/// after it.
const LOCALS: &[(&str, &str)] = &[
    ("", ""),
    ("let X = {| Red = 4 |}\n", ""),
    ("type X = Red | Blue\n", ""),
    ("", "type X = Red | Blue\n"),
    ("", "module X =\n    let Red = 4\n"),
];

const USES: &[&str] = &[
    "let value () = X\n",
    "let head () = X.Red\n",
    "let pattern v = match v with X -> 1 | _ -> 0\n",
    "let caseOf v = match v with X.Red -> 1 | _ -> 0\n",
    "let path () = A.X\n",
    "let pathHead () = A.X.Red\n",
    "let pathCase v = match v with A.X.Red -> 1 | _ -> 0\n",
];

/// The files of a program that declares `places` in order, `name` standing for
/// what the pattern binds.
fn files(places: &[usize], one_file: bool, local: usize, name: &str) -> Vec<(String, String)> {
    let texts: Vec<String> = places
        .iter()
        .map(|&p| PLACES[p].1.replace('~', "    ").replace('@', name))
        .collect();
    let mut out: Vec<(String, String)> = if one_file {
        vec![(
            "F0.fs".to_string(),
            format!("namespace N\n\n{}", texts.join("\n")),
        )]
    } else {
        texts
            .iter()
            .enumerate()
            .map(|(i, text)| (format!("F{i}.fs"), format!("namespace N\n\n{text}")))
            .collect()
    };
    let (before, after) = LOCALS[local];
    let uses = USES.concat();
    out.push((
        "Use.fs".to_string(),
        format!("module Use\n\n{before}open N\n{after}\n{uses}"),
    ));
    out
}

fn resolved(files: &[(String, String)]) -> ResolvedProject {
    let tree: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, s)| (n.as_str(), s.as_str()))
        .collect();
    resolve_project_files(&project(&tree), fsharp_core_env())
}

/// What the walk commits to in the last file: where, and what it names.
fn answers(project: &ResolvedProject) -> Vec<((usize, usize), String)> {
    let last = project.files().len() - 1;
    let file = project.file(last);
    let mut out: Vec<((usize, usize), String)> = file
        .resolutions()
        .iter()
        .filter(|(_, r)| !matches!(r, Resolution::Deferred(_) | Resolution::Unresolved))
        .map(|(range, r)| {
            let named = match (project.item_def(*r), file.resolved_def(*r)) {
                (Some((i, def)), _) => format!("{i}:{:?}", def.range),
                (None, Some(def)) => format!("{last}:{:?}", def.range),
                (None, None) => format!("{r:?}"),
            };
            (
                (usize::from(range.start()), usize::from(range.end())),
                named,
            )
        })
        .collect();
    out.sort();
    out
}

/// Every ordered choice of up to three places, no two of one kind, one a pattern's.
fn choices() -> Vec<Vec<usize>> {
    fn grow(chosen: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        if chosen.iter().any(|&p| PLACES[p].1.contains('@')) {
            out.push(chosen.clone());
        }
        if chosen.len() == 3 {
            return;
        }
        for (p, place) in PLACES.iter().enumerate() {
            if chosen.iter().all(|&q| PLACES[q].0 != place.0) {
                chosen.push(p);
                grow(chosen, out);
                chosen.pop();
            }
        }
    }
    let mut out = Vec::new();
    grow(&mut Vec::new(), &mut out);
    out
}

#[test]
fn a_name_that_a_pattern_binds_only_takes_answers_away() {
    let mut programs: Vec<(Vec<usize>, bool, usize)> = Vec::new();
    let (triples, fewer): (Vec<_>, Vec<_>) = choices().into_iter().partition(|c| c.len() == 3);
    for places in fewer {
        for one_file in [false, true] {
            if one_file && places.len() == 1 {
                continue;
            }
            for local in 0..LOCALS.len() {
                programs.push((places.clone(), one_file, local));
            }
        }
    }
    for (i, places) in triples.into_iter().enumerate() {
        programs.push((places, i / LOCALS.len() % 2 == 1, i % LOCALS.len()));
    }
    let graded = par_map(programs.len(), |i| {
        let (places, one_file, local) = &programs[i];
        let bound = files(places, *one_file, *local, "X");
        let with = answers(&resolved(&bound));
        let without = answers(&resolved(&files(places, *one_file, *local, "Q")));
        let text = &bound.last().expect("the file of the uses").1;
        let added: Vec<String> = with
            .iter()
            .filter(|answer| !without.contains(answer))
            .map(|((from, to), named)| {
                let line = text[..*from].matches('\n').count();
                let used = text.lines().nth(line).unwrap_or_default();
                format!("`{}` in `{used}` is {named}", &text[*from..*to])
            })
            .collect();
        let taken = without
            .iter()
            .filter(|answer| !with.contains(answer))
            .count();
        let failure = (!added.is_empty()).then(|| {
            let shown: Vec<String> = bound.iter().map(|(n, s)| format!("--- {n}\n{s}")).collect();
            format!("{}\n{}", added.join("\n"), shown.join(""))
        });
        (failure, taken)
    });
    let taken: usize = graded.iter().map(|(_, taken)| taken).sum();
    let failures: Vec<String> = graded.into_iter().filter_map(|(f, _)| f).collect();
    eprintln!(
        "pattern_bound_withdrawals: {} programs, {taken} answers taken away, {} programs with one added",
        programs.len(),
        failures.len()
    );
    assert!(
        taken > 0,
        "the binding took no answer away, so nothing was tested"
    );
    let shortest = failures.iter().min_by_key(|f| f.len());
    assert!(
        failures.is_empty(),
        "{} programs of {} have an answer only because of a name that a pattern binds. The shortest:\n{}",
        failures.len(),
        programs.len(),
        shortest.expect("one failed")
    );
}
