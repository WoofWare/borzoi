//! Grading every answer of a file of a project, and its exact declaration,
//! against FCS checking the same files as one project.

use std::path::PathBuf;

use super::{FileUses, unmodelled_project_binder_failures};
use crate::unmodelled_contributor_grid::{agrees, render_fcs};
use borzoi_cst::syntax::TextRange;
use borzoi_sema::{AssemblyEnv, Resolution, ResolvedProject};

/// Grades the files `graded` of a project, by their place in it, against FCS:
/// every answer but a deferral, in the main map and the attribute map, must
/// agree with one of FCS's records
/// at its range, definitions included (FCS spans a member reached through a
/// path from the path's first identifier, the `global` marker included). An
/// entity at the record's last identifier alone may instead agree with a
/// record that ends where it ends and starts earlier: FCS spans a type path's
/// type over the whole path, where we name it at the last identifier. An
/// `Unresolved` agrees with none. Every binder FCS declares must be one the
/// walk interns or declines.
///
/// A disagreeing answer that `excused` accepts is a known wrong, not a
/// failure. Returns the failures, and the file and the range of each excused
/// answer.
pub fn grade(
    label: &str,
    env: &AssemblyEnv,
    proj: &ResolvedProject,
    written: &[(PathBuf, String)],
    fcs: &[FileUses],
    graded: &[usize],
    excused: impl Fn(usize, TextRange, Resolution) -> bool,
) -> (Vec<String>, Vec<(usize, TextRange)>) {
    let mut failures = unmodelled_project_binder_failures(label, proj, written, fcs);
    let paths: Vec<PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
    let mut excused_at = Vec::new();
    for &probe_idx in graded {
        let file = proj.file(probe_idx);
        for (map, answers) in [
            ("", file.resolutions()),
            (" ATTRIBUTE", file.attribute_resolutions()),
        ] {
            for (range, res) in answers {
                if matches!(res, Resolution::Deferred(_)) {
                    continue;
                }
                // An entity alone may be recorded at a narrower range than FCS's:
                // a type path names its type at the last identifier, and only
                // there, one identifier after a dot.
                let (start, end) = (usize::from(range.start()), usize::from(range.end()));
                let source = &written[probe_idx].1;
                let text = &source[start..end];
                let last_identifier = source[..start].ends_with('.')
                    && (!text.contains('.') || (text.starts_with("``") && text.ends_with("``")));
                let covering: Vec<_> = fcs[probe_idx]
                    .uses
                    .iter()
                    .filter(|u| {
                        u.end == end
                            && (u.start == start
                                || (u.start < start
                                    && last_identifier
                                    && matches!(res, Resolution::Entity(_))))
                    })
                    .collect();
                if covering
                    .iter()
                    .any(|u| agrees(env, proj, &paths, probe_idx, *res, u))
                {
                    continue;
                }
                if map.is_empty() && excused(probe_idx, *range, *res) {
                    excused_at.push((probe_idx, *range));
                    continue;
                }
                let theirs: Vec<String> = covering.iter().map(|u| render_fcs(Some(u))).collect();
                let line = source[..start].rfind('\n').map_or(0, |at| at + 1);
                failures.push(format!(
                    "  {label} [WRONG{map} at {range:?}]\n    FCS:  {}\n    ours: {res:?}\n    \
                     line: {:?}",
                    theirs.join(" + "),
                    source[line..].lines().next().unwrap_or(""),
                ));
            }
        }
    }
    excused_at.sort_by_key(|(file, r)| (*file, r.start(), r.end()));
    (failures, excused_at)
}

/// The declaration that the answer `res` of the file `index` names, written out:
/// for one of the project, its file, its line and its text, such as
/// `Earlier.fs:3 x`; for one of an assembly, its full name.
pub fn declaration(
    env: &AssemblyEnv,
    proj: &ResolvedProject,
    written: &[(PathBuf, String)],
    index: usize,
    res: Resolution,
) -> String {
    let (file, range) = match res {
        Resolution::Entity(of) => return env.entity_full_name(of),
        Resolution::Member { parent, idx } => {
            let of = env.entity_full_name(parent);
            return format!("{of}.{}", env.member_display_name(parent, idx));
        }
        Resolution::UnionCase { union, case } => {
            let of = env.entity_full_name(union);
            return format!("{of}.{}", env.union_case_name(union, case));
        }
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
            let (file, def) = proj.item_def(res).expect("the item's declaration");
            (file, def.range)
        }
        Resolution::Local(_) => {
            let def = proj.file(index).resolved_def(res);
            (index, def.expect("the local's declaration").range)
        }
        Resolution::Deferred(_) | Resolution::Unresolved => panic!("no answer: {res:?}"),
    };
    let (path, source) = &written[file];
    let line = source[..usize::from(range.start())].matches('\n').count() + 1;
    let name = path.file_name().unwrap().to_string_lossy();
    format!("{name}:{line} {}", &source[range])
}
