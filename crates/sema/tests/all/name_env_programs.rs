//! The model of F#'s name environment ([`name_env`](crate::name_env)) held to
//! F#'s own tables over small programs that use the project and its libraries
//! together.
//!
//! The programs were written to break a model of this kind, and each of them did, or
//! a change to it: `tests/fixtures/name_env_programs.txt`. After `### ` is what one
//! is about, and `-- F` starts each of its files, if it has more than one. A line
//! that F# rejects ends with `// an error`.

use std::cell::RefCell;
use std::collections::BTreeSet;

use borzoi_oracle_harness::par_map::par_map;

use crate::name_env::compare::{Project, check_after, compare_all, whole_text};
use crate::name_env::declared::Cause;
use crate::name_env::library::Libraries;

const PROGRAMS: &str = include_str!("../fixtures/name_env_programs.txt");

/// Every word of the files that may be a name.
fn words(files: &Project) -> BTreeSet<&str> {
    let is_part = |c: char| c.is_alphanumeric() || c == '_' || c == '\'';
    let words = files
        .iter()
        .flat_map(|(text, _)| text.split(move |c| !is_part(c)));
    let is_name = |w: &&str| w.starts_with(|c: char| c.is_alphabetic() || c == '_');
    words.filter(is_name).collect()
}

/// At every name that F# looks up in each program, all that the model knows of
/// every name in the program is what F# has.
///
/// The one thing that isn't known of FSharp.Core and that stands before everything
/// is left out: whether `AsyncReturn` has cases, and it has none.
#[test]
fn a_program_and_its_libraries_are_as_f_sharp_has_them() {
    thread_local! {
        static LIBRARIES: RefCell<Libraries> =
            RefCell::new(Libraries::without_marks_of([Cause::HiddenCases]));
    }
    let programs: Vec<&str> = PROGRAMS.split("### ").skip(1).collect();
    let outcomes = par_map(programs.len(), |i| {
        let (what, text) = programs[i].split_once('\n').unwrap();
        let files = text.split("-- F\n").filter(|file| !file.is_empty());
        let files: Project = files
            .map(|file| {
                let lines = file.lines().zip(1..);
                let may_fail = lines.filter(|(line, _)| line.ends_with("// an error"));
                (file.to_owned(), may_fail.map(|(_, n)| n).collect())
            })
            .collect();
        let names: Vec<&str> = words(&files).into_iter().collect();
        let label = format!("name_env_programs_{i}");
        let checked = check_after(&label, &files, Some(&names), |references| {
            LIBRARIES.with_borrow_mut(|l| l.before_the_first_file(references))
        });
        let checked = checked.unwrap_or_else(|| panic!("F# accepts {what}"));
        let outcome = compare_all(&checked, &names);
        if let Some(difference) = &outcome.difference {
            panic!("{what}:\n{}\n{difference}", whole_text(&files));
        }
        assert!(outcome.entries > 0, "{what}");
        (outcome.entries, outcome.unknown)
    });
    let entries: usize = outcomes.iter().map(|(entries, _)| entries).sum();
    let unknown: usize = outcomes.iter().map(|(_, unknown)| unknown).sum();
    println!(
        "{} programs, {entries} entries, {unknown} unknown",
        programs.len()
    );
    assert!(
        entries > unknown,
        "{unknown} unknown and {entries} compared"
    );
}
