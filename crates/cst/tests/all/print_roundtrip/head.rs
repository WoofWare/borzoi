//! A closed table of how something is written, part by part, held to FCS.
//!
//! A table gives each part of a member's text, in the order they are written,
//! every construct F#'s grammar admits there in the small, and what the
//! lowering makes of it: kept, or declined for a reason of the construct's
//! own. [`hold`] takes every text one or two spellings away from a plain one,
//! so that no construct is one the lowering drops without a word.

use borzoi_print::print_impl_file;
use borzoi_print::version::{DefaultVersion, Version};

use super::check::{check_standalone_errors, check_text_errors};
use super::check_level::{SourceKind, check, compare};
use super::lower::lower_file_strict;
use super::members::{clean, reading, report, tree_of};
use crate::common::par_map;

/// What the lowering makes of a spelling of a part.
#[derive(Clone, Copy)]
pub enum Reading {
    /// The tree holds it.
    Kept,
    /// It is declined for this reason.
    Declined(&'static str),
}

use Reading::{Declined, Kept};

/// A part's spellings, the first the one the others are varied from.
pub type Part = &'static [(&'static str, Reading)];

/// Every choice of a spelling for each of `parts` that takes the first of all
/// but at most two.
fn choices(parts: &[Part]) -> Vec<Vec<usize>> {
    let plain = vec![0; parts.len()];
    let mut varied = vec![plain.clone()];
    for (i, part) in parts.iter().enumerate() {
        for a in 1..part.len() {
            let mut one = plain.clone();
            one[i] = a;
            varied.push(one.clone());
            for (j, other) in parts.iter().enumerate().skip(i + 1) {
                for b in 1..other.len() {
                    let mut two = one.clone();
                    two[j] = b;
                    varied.push(two);
                }
            }
        }
    }
    varied
}

/// Fails unless every member of [`choices`] that FCS accepts is declined for
/// the reason of a spelling in it, or has none and its printing checks as it
/// does, and each spelling is in one FCS accepts. `file` is a file of the
/// members it is given.
pub fn hold(parts: &[Part], file: impl Fn(&[&String]) -> String + Sync) {
    hold_after("", parts, file);
}

/// [`hold`], of files that FCS checks after `declarations`, which the tree need
/// not hold.
pub fn hold_after(declarations: &str, parts: &[Part], file: impl Fn(&[&String]) -> String + Sync) {
    let lang = DefaultVersion::LANGUAGE;
    let heads = choices(parts);
    let spellings = |i: usize| parts.iter().zip(&heads[i]).map(|(part, &k)| part[k]);
    let members: Vec<String> = (0..heads.len())
        .map(|i| spellings(i).map(|(text, _)| text).collect())
        .collect();
    let texts: Vec<String> = members.iter().map(|member| file(&[member])).collect();
    let after = |text: &String| format!("{declarations}{text}");
    let errors = check_text_errors(&texts.iter().map(after).collect::<Vec<_>>(), lang);
    let accepted: Vec<usize> = (0..heads.len()).filter(|&i| errors[i].is_empty()).collect();
    let lowered = par_map(accepted.len(), |i| {
        lower_file_strict::<DefaultVersion>(&reading(&texts[accepted[i]], lang)).map(|_| ())
    });
    let mut kept = Vec::new();
    let mut failures = Vec::new();
    for (&i, lowered) in accepted.iter().zip(lowered) {
        let member = &members[i];
        let reasons: Vec<&str> = spellings(i)
            .filter_map(|(_, reading)| match reading {
                Kept => None,
                Declined(why) => Some(why),
            })
            .collect();
        match lowered {
            Ok(()) if reasons.is_empty() => kept.push(member),
            Ok(()) => failures.push(format!("kept, not declined for {reasons:?}: {member}")),
            Err(why) if reasons.contains(&why.0) => {}
            Err(why) => failures.push(format!("declined for {why:?}, not {reasons:?}: {member}")),
        }
    }
    for (k, part) in parts.iter().enumerate() {
        for (a, (spelling, _)) in part.iter().enumerate() {
            if !accepted.iter().any(|&i| heads[i][k] == a) {
                failures.push(format!("FCS accepts no member with {spelling:?}"));
            }
        }
    }
    failures.extend(printings_check_after(declarations, &kept, file));
    report(failures);
}

/// How the printings of `members` check otherwise than they do. Many go to a
/// `file`, as a check costs far more than a member does; a file that differs
/// is then taken member by member.
pub fn printings_check(
    members: &[&String],
    file: impl Fn(&[&String]) -> String + Sync,
) -> Vec<String> {
    printings_check_after("", members, file)
}

/// [`printings_check`], of files after `declarations`.
fn printings_check_after(
    declarations: &str,
    members: &[&String],
    file: impl Fn(&[&String]) -> String + Sync,
) -> Vec<String> {
    let files: Vec<&[&String]> = members.chunks(40).collect();
    let differ = par_map(files.len(), |i| {
        let checks_as =
            |members: &[&String]| use_checks_as_its_printing(declarations, &file(members));
        let Err(of_file) = checks_as(files[i]) else {
            return Vec::new();
        };
        let mut alone: Vec<String> = files[i]
            .iter()
            .filter_map(|member| checks_as(&[*member]).err())
            .collect();
        if alone.is_empty() {
            alone.push(of_file);
        }
        alone
    });
    differ.into_iter().flatten().collect()
}

/// Every text of `parts` that takes the plain spelling of all but at most one,
/// which the tree keeps.
pub fn plain_with(parts: &[Part]) -> Vec<String> {
    let mut texts = vec![parts.iter().map(|part| part[0].0).collect::<String>()];
    for (i, varied) in parts.iter().enumerate() {
        for (spelling, reading) in &varied[1..] {
            if matches!(reading, Kept) {
                texts.push(
                    (0..parts.len())
                        .map(|k| if k == i { spelling } else { parts[k][0].0 })
                        .collect(),
                );
            }
        }
    }
    texts
}

/// Fails unless each of `uses`, a file's declarations after `declarations`,
/// checks as its printing does there. The two are apart as the tree need not
/// hold what a use is of.
pub fn uses_check_as_their_printings(declarations: &str, uses: &[&str]) {
    let failures = par_map(uses.len(), |i| {
        use_checks_as_its_printing(declarations, uses[i]).err()
    });
    report(failures.into_iter().flatten().collect());
}

/// Fails unless `text` checks as its printing does, each after `declarations`.
fn use_checks_as_its_printing(declarations: &str, text: &str) -> Result<(), String> {
    let printed = print_impl_file(&tree_of::<DefaultVersion>(text));
    let after = |text: &str| format!("{declarations}{text}");
    let verdict = compare(
        &clean(&after(text)),
        &check(&after(&printed), SourceKind::File),
    )
    .to_string();
    if verdict == "same" {
        return Ok(());
    }
    Err(format!("{verdict}:\n{text}--- printed ---\n{printed}"))
}

/// Fails unless FCS's checker accepts at `V` each of `files`, declarations and
/// a text after them, and the text's printing after them. A text with no
/// declarations before it may be one FCS accepts at no version.
pub fn accepted_at<V: Version>(files: &[(&str, String)]) {
    let failures = par_map(files.len(), |i| {
        let (before, text) = &files[i];
        let of_text = check_standalone_errors(&format!("{before}{text}"), V::LANGUAGE);
        if !of_text.is_empty() {
            let refused = before.is_empty()
                && !check_standalone_errors(text, DefaultVersion::LANGUAGE).is_empty();
            return (!refused).then(|| format!("{of_text:?}\n{text}"));
        }
        let printed = print_impl_file(&tree_of::<V>(text));
        let errors = check_standalone_errors(&format!("{before}{printed}"), V::LANGUAGE);
        (!errors.is_empty()).then(|| format!("{errors:?}\n{text}--- printed ---\n{printed}"))
    });
    report(failures.into_iter().flatten().collect());
}
