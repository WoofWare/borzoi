//! Check how the two inferences of a file are combined.
//!
//! We infer a file cautiously, and also trustingly if that could make a
//! difference, and publish only what both give (`Assumption` in
//! `crates/sema/src/infer/mod.rs`). For each project here, we check that:
//!
//! - **caution only takes answers away**: every answer that we publish is one
//!   that trusting inference alone gives;
//! - **we never skip an inference that matters**: always running both gives the
//!   same result as running the second only when needed.
//!
//! Neither check needs F#. [`super::infer_inside_diff`] checks the answers
//! themselves.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_oracle_harness::par_map::par_map;
use borzoi_oracle_harness::stack_probe::on_stack;
use borzoi_sema::test_support::{InferenceRuns, with_inference_runs};
use borzoi_sema::{
    AssemblyEnv, PrecedingTypes, ProjectFile, ProjectItems, SourceFile, SyntaxRecovery,
    WALK_STACK_BYTES, infer_file, infer_project, qualified_names, resolve_file,
    resolve_project_files,
};

use crate::common::full_bcl_env;
use crate::infer_corpus_dump::{
    collect_sources, directory_order, dump_exports, dump_file, parse_source, read_source,
};

/// Every line of the dump `text` with the section it is in, if it is an answer:
/// a type, a binder, a member, a receiver, or a type for later files to use.
fn answers(text: &str) -> BTreeSet<(&str, &str)> {
    let mut section = "";
    let mut answers = BTreeSet::new();
    for line in text.lines() {
        if !line.starts_with(' ') {
            section = line.split(' ').next().expect("a word");
        } else if section != "incompleteness" && !line.contains(" declined ") {
            answers.insert((section, line));
        }
    }
    answers
}

/// Check the project of `files` at `paths`. Returns how many answers caution
/// takes away.
fn check(
    env: &AssemblyEnv,
    paths: &[PathBuf],
    parsed: Vec<(SourceFile, SyntaxRecovery)>,
) -> Result<usize, String> {
    let (trees, recoveries): (Vec<_>, Vec<_>) = parsed.into_iter().unzip();
    let names = qualified_names(&trees, paths);
    let files: Vec<ProjectFile> = trees
        .into_iter()
        .zip(names)
        .zip(recoveries)
        .map(|((file, name), recovery)| ProjectFile::new(file, name, recovery))
        .collect();
    let resolved = resolve_project_files(&files, env);
    // What inference gives, and the same as text for each file.
    let infer = |runs| {
        let project = with_inference_runs(runs, || infer_project(&files, &resolved, env));
        let dump = |i| {
            let file = resolved.file(i);
            project.file(i).map_or(String::new(), |inferred| {
                dump_file(env, file, inferred).0 + &dump_exports(env, file, &project)
            })
        };
        let dumps = (0..files.len()).map(dump).collect::<Vec<String>>();
        (project, dumps)
    };
    let (project, published) = infer(InferenceRuns::AsNeeded);
    let (project_of_both, both) = infer(InferenceRuns::Both);
    let (_, trusting) = infer(InferenceRuns::Trusting);
    let mut taken_away = 0;
    for (i, path) in paths.iter().enumerate() {
        let path = path.display();
        if published[i] != both[i] {
            let (a, b) = (answers(&published[i]), answers(&both[i]));
            let differ: Vec<_> = a.symmetric_difference(&b).take(4).collect();
            return Err(format!(
                "{path}: running both gives another result: {differ:?}"
            ));
        }
        let (published, trusting) = (answers(&published[i]), answers(&trusting[i]));
        if let Some(answer) = published.difference(&trusting).next() {
            return Err(format!("{path}: only caution gives {answer:?}"));
        }
        taken_away += trusting.len() - published.len();
    }
    // The text leaves some things out, for example the type of a value in
    // dispute, which a later file's trusting inference uses.
    if project != project_of_both {
        let first = paths[0].display();
        return Err(format!(
            "{first}: running both gives another result for the project, which the text \
             doesn't show"
        ));
    }
    Ok(taken_away)
}

/// Run `check` on each of `projects`. Caution must take something away from one
/// of them.
fn check_all<P>(projects: &[P], check: fn(P) -> Result<usize, String>)
where
    P: Clone + Send + Sync + 'static,
{
    let results = par_map(projects.len(), |i| {
        let project = projects[i].clone();
        on_stack(WALK_STACK_BYTES, move || check(project))
    });
    let failures: Vec<&String> = results.iter().filter_map(|r| r.as_ref().err()).collect();
    assert!(
        failures.is_empty(),
        "{} of {} projects fail, the first with: {}",
        failures.len(),
        projects.len(),
        failures[0]
    );
    let taken_away: usize = results.iter().flatten().sum();
    println!(
        "{} projects, {taken_away} answers taken away",
        projects.len()
    );
    assert!(taken_away > 0, "caution makes no difference here");
}

/// Check the programs that `infer_inside_diff` compares with F#. Each file of
/// them gets a second one, which uses every function of the first.
#[test]
fn caution_only_takes_answers_away() {
    check_all(&super::infer_inside_diff::sources(), |source| {
        let mut later = "module Later\nopen Inside\n".to_owned();
        for f in 0..source.matches("\nlet f").count() {
            later.push_str(&format!("let v{f} = (int (f{f} 1)).Foo(f{f})\n"));
        }
        let parsed = [source, later].map(|text| {
            let parsed = parse(&text);
            assert!(parsed.errors.is_empty(), "{:?}\n{text}", parsed.errors);
            let recovery = SyntaxRecovery::of(&parsed);
            let file = ImplFile::cast(parsed.root).expect("impl file");
            (SourceFile::Impl(file), recovery)
        });
        let paths = ["/p/Inside.fs", "/p/Later.fs"].map(PathBuf::from);
        check(full_bcl_env(), &paths, parsed.into())
    });
}

/// Check the corpus, with each directory as a project.
#[test]
#[ignore = "infers the whole corpus several times; run with --ignored under nix develop"]
fn caution_only_takes_answers_away_over_the_corpus() {
    let Some(root) = std::env::var_os("BORZOI_CORPUS") else {
        eprintln!("BORZOI_CORPUS unset; skipping the corpus.");
        return;
    };
    let mut dirs = BTreeMap::new();
    collect_sources(Path::new(&root), &mut dirs);
    let dirs: Vec<Vec<PathBuf>> = dirs.into_values().collect();
    check_all(&dirs, |mut paths| {
        directory_order(&mut paths);
        let (paths, parsed): (Vec<_>, Vec<_>) = paths
            .into_iter()
            .filter_map(|p| read_source(&p).map(|text| (parse_source(&p, &text), p)))
            .map(|(parsed, p)| (p, parsed))
            .unzip();
        check(super::infer_corpus_diff::ref_pack_env(), &paths, parsed)
    });
}

/// If only trusting inference types a value, no later file may use that type.
/// But trusting inference of the later file must still see it.
#[test]
fn a_disputed_type_reaches_only_trusting_inference_of_later_files() {
    let env = full_bcl_env();
    let sources = [
        "module A\nlet u = List.head [ 1 ]\nlet both (x: 'a) (y: 'a) = x\n\
         let onBool (x: bool) = 1\n\
         let a p =\n    let v = both u (fun z -> onBool p)\n    p\n",
        "module B\nlet b = A.a\nlet c = (A.a true, 1)\nlet d x = (A.a x, x)\n",
        "module C\nlet e = B.b\n",
    ];
    let paths = ["A.fs", "B.fs", "C.fs"].map(PathBuf::from);
    let files = || sources.map(|source| parse_source(Path::new("A.fs"), source));
    let taken_away = check(env, &paths, files().into()).expect("caution only takes away");
    // The types of `a`, `b`, `c`, `d`, `e` and what is inside them.
    assert!(taken_away >= 10, "only {taken_away} taken away");
    let (trees, recoveries): (Vec<_>, Vec<_>) = files().into_iter().unzip();
    let names = qualified_names(&trees, &paths);
    let files: Vec<ProjectFile> = trees
        .into_iter()
        .zip(names)
        .zip(recoveries)
        .map(|((file, name), recovery)| ProjectFile::new(file, name, recovery))
        .collect();
    let resolved = resolve_project_files(&files, env);
    let typed = |runs| {
        let project = with_inference_runs(runs, || infer_project(&files, &resolved, env));
        [1, 2].map(|i| project.file(i).expect("inferred").def_types().len())
    };
    assert_eq!(typed(InferenceRuns::Trusting), [4, 1]);
    assert_eq!(typed(InferenceRuns::AsNeeded), [0, 0]);
}

/// Check how many answers caution takes away from a few programs. In each of
/// them F# skips some code, or may reject a pattern.
#[test]
fn caution_takes_away_only_so_many_answers() {
    let programs: [(&str, usize); 3] = [
        // F# skips the field, so nothing fixes the type of `p`.
        ("let f p =\n    let () = A (onBool p)\n    p\n", 0),
        // F# checks the condition whatever `u` is, so it fixes the type of `p`.
        // The `()` may be skipped.
        (
            "let u = List.head [ () ]\nlet f p =\n    let v = both u (if p then ())\n    p\n",
            0,
        ),
        // F# drops `g` for its parameter, but not the `let` before it. We lose the
        // type of `f`, for this file and for later ones, and that of the last `k`.
        (
            "let f (b: bool) =\n    let k = 1\n    let g (:? int) = 1\n    k\n",
            3,
        ),
    ];
    for (program, expected) in programs {
        let source = format!(
            "module A\ntype D = A of int | B\nlet onBool (x: bool) = 1\nlet both (x: 'a) (y: 'a) = x\n{program}"
        );
        let file = parse_source(Path::new("A.fs"), &source);
        let taken_away = check(full_bcl_env(), &[PathBuf::from("A.fs")], vec![file])
            .expect("caution only takes away");
        assert_eq!(taken_away, expected, "answers taken away in\n{program}");
    }
}

/// If nothing inside a form mentions anything outside it, caution takes away
/// only answers from inside it: we can still tell the type of everything else.
#[test]
fn caution_leaves_what_is_outside_a_form() {
    let env = full_bcl_env();
    let mut taken_away = 0;
    for (source, forms) in super::infer_inside_diff::sources_with_forms() {
        let infer = |runs| {
            let parsed = parse(&source);
            let recovery = SyntaxRecovery::of(&parsed);
            let file = ImplFile::cast(parsed.root).expect("impl file");
            let resolved = resolve_file(&file, &ProjectItems::default(), env, &recovery);
            let none = PrecedingTypes::default();
            let inferred = with_inference_runs(runs, || infer_file(&file, &resolved, env, &none));
            let at = |r: TextRange| (usize::from(r.start()), usize::from(r.end()));
            let mut answers = BTreeSet::new();
            for (r, ty) in inferred.types() {
                answers.insert((at(*r), ty.render(env)));
            }
            for (def, ty) in inferred.def_types() {
                answers.insert((at(resolved.def(*def).range), ty.render(env)));
            }
            for (r, member) in inferred.member_resolutions() {
                answers.insert((at(*r), format!("{member:?}")));
            }
            for (r, ty) in inferred.receiver_types() {
                answers.insert((at(r), format!("receiver {}", ty.render(env))));
            }
            answers
        };
        let published = infer(InferenceRuns::AsNeeded);
        for ((start, end), ty) in infer(InferenceRuns::Trusting).difference(&published) {
            taken_away += 1;
            let is_inside = forms.iter().any(|f| f.start <= *start && *end <= f.end);
            let function = source[..*start].rfind("\nlet ").map_or(0, |i| i + 1);
            let line = source[*end..]
                .find("\nlet ")
                .map_or(source.len(), |i| end + i);
            assert!(
                is_inside,
                "{ty} at `{}` is taken away in\n{}",
                &source[*start..*end],
                &source[function..line]
            );
        }
    }
    assert!(taken_away > 0, "caution makes no difference here");
}
