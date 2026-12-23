//! What a file resolved and inferred **alone** loses when its env says it
//! read nothing (`Gap::UnreadReference` over an empty env) rather than
//! claiming to be complete (`AssemblyEnv::default()`).
//!
//! The property: the unread env only withdraws. Every name it commits, and
//! every binder and expression type it publishes, the complete empty env
//! answers the same. [`the_unread_env_only_withdraws`] checks it over the
//! programs of the unread-reference table and the snippets of
//! `resolve_incomplete_projection`, which need no .NET with an empty env.
//!
//! [`orphan_withdrawals_by_kind`] (ignored, a one-off measurement) counts
//! what is withdrawn over a directory of real F#, by kind
//! ([`Withdrawn`]), and prints the counts.
//!
//! ```sh
//! nix develop -c cargo test -p borzoi-sema --test all \
//!     orphan_answers::orphan_withdrawals_by_kind -- --ignored --nocapture
//! ```

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, SyntaxKind, SyntaxNode, TextRange};
use borzoi_sema::test_support::missing::{Gap, lacking};
use borzoi_sema::test_support::unread_reference_rows::programs;
use borzoi_sema::{
    AssemblyEnv, DeclineCause, InferredFile, PrecedingTypes, ProjectItems, Resolution,
    ResolvedFile, SyntaxRecovery, WALK_STACK_BYTES, infer_file, resolve_file,
};

use crate::resolve_incomplete_projection::{ASSEMBLY_FREE_SOURCES, ASSEMBLY_READING_SOURCES};

/// A file resolved and inferred alone against `env`, or `None` where it
/// does not parse cleanly.
fn analyse(src: &str, env: &AssemblyEnv) -> Option<(SyntaxNode, ResolvedFile, InferredFile)> {
    let parsed = parse(src);
    if !parsed.errors.is_empty() {
        return None;
    }
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root)?;
    let resolved = resolve_file(&file, &ProjectItems::default(), env, &recovery);
    let inferred = infer_file(&file, &resolved, env, &PrecedingTypes::default());
    Some((file.syntax().clone(), resolved, inferred))
}

/// A committed resolution, named by what it is rather than by the ids of
/// the walk that made it: a declaration of the file by its range.
fn named(rf: &ResolvedFile, res: Resolution) -> Option<String> {
    match res {
        Resolution::Deferred(_) => None,
        Resolution::Local(_) | Resolution::Item(_) => Some(match rf.resolved_def(res) {
            Some(def) => format!("def {:?}", def.range),
            None => format!("{res:?}"),
        }),
        other => Some(format!("{other:?}")),
    }
}

/// Every answer of one analysis: names (resolutions, attribute resolutions,
/// inference's member resolutions, and the binders the walk interns, each
/// under its own tag) and types (of binders, by their range and spelling,
/// and of expressions).
#[derive(Default)]
struct Answers {
    names: HashMap<(u8, TextRange), String>,
    binder_types: HashMap<(TextRange, String), String>,
    /// Keyed as the binder types are, with no spelling.
    expr_types: HashMap<(TextRange, String), String>,
}

fn answers(env: &AssemblyEnv, rf: &ResolvedFile, inf: &InferredFile) -> Answers {
    let mut out = Answers::default();
    for (tag, map) in [(0u8, rf.resolutions()), (1, rf.attribute_resolutions())] {
        for (&range, &res) in map {
            if let Some(name) = named(rf, res) {
                out.names.insert((tag, range), name);
            }
        }
    }
    for (&range, &res) in inf.member_resolutions() {
        if let Some(name) = named(rf, res) {
            out.names.insert((2, range), name);
        }
    }
    for def in rf.defs() {
        out.names
            .insert((3, def.range), format!("binder {}", def.spelling(env)));
    }
    for (&def, ty) in inf.def_types() {
        let def = rf.def(def);
        out.binder_types
            .insert((def.range, def.spelling(env).into_owned()), ty.render(env));
    }
    for (&range, ty) in inf.types() {
        out.expr_types
            .insert((range, String::new()), ty.render(env));
    }
    out
}

/// Every answer `unread` gives that `complete` does not give identically.
fn added(complete: &Answers, unread: &Answers) -> Vec<String> {
    let mut out = Vec::new();
    for (k, v) in &unread.names {
        if complete.names.get(k) != Some(v) {
            out.push(format!("name {k:?}: {v}"));
        }
    }
    for (what, c, u) in [
        ("binder type", &complete.binder_types, &unread.binder_types),
        ("expression type", &complete.expr_types, &unread.expr_types),
    ] {
        for (k, v) in u {
            if c.get(k) != Some(v) {
                out.push(format!("{what} {k:?}: {v}"));
            }
        }
    }
    out
}

fn unread_empty() -> AssemblyEnv {
    lacking(&AssemblyEnv::default(), &[Gap::UnreadReference])
}

/// The unread env commits nothing the complete one does not, over every
/// file of the unread-reference table and the incomplete-projection
/// snippets.
#[test]
fn the_unread_env_only_withdraws() {
    let complete = AssemblyEnv::default();
    let unread = unread_empty();
    let sources: Vec<String> = programs()
        .into_iter()
        .flat_map(|p| p.files)
        .chain(
            ASSEMBLY_READING_SOURCES
                .iter()
                .chain(ASSEMBLY_FREE_SOURCES)
                .map(|s| (*s).to_string()),
        )
        .collect();
    let mut failures = Vec::new();
    let mut withdrawn = 0usize;
    for src in &sources {
        let (_, rc, ic) = analyse(src, &complete).expect("every source parses");
        let (_, ru, iu) = analyse(src, &unread).expect("every source parses");
        let (c, u) = (answers(&complete, &rc, &ic), answers(&unread, &ru, &iu));
        let size = |a: &Answers| a.names.len() + a.binder_types.len() + a.expr_types.len();
        withdrawn += size(&c).saturating_sub(size(&u));
        for a in added(&c, &u) {
            failures.push(format!("{src:?}\n    {a}"));
        }
    }
    assert!(
        failures.is_empty(),
        "the unread env commits what the complete one does not:\n{}",
        failures.join("\n")
    );
    // Non-vacuity: the sources include uses an `open` follows, which the
    // unread env withdraws.
    assert!(withdrawn > 0, "the unread env withdrew nothing");
}

/// The kinds of answer the unread env withdraws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Withdrawn {
    /// A use of the file's own name after an `open` that follows its
    /// declaration (declined `IncompleteAssemblies`), outside a computation
    /// expression.
    OwnNameOpenedOver,
    /// Of those, a use of a name declared in a nested module of the file
    /// where the only `open` written between declaration and use (by text
    /// position, in any module) names that module by its last segment.
    OwnModuleOpened,
    /// A name inside a computation expression.
    InComputationExpression,
    /// A resolution or attribute resolution declined for any other cause,
    /// outside a computation expression, by the cause's label (`unrecorded`
    /// where the unread env records no decline site): the attribute's
    /// spelling no longer trusted among them.
    OtherName(&'static str),
    /// A member resolution of inference's, outside a computation
    /// expression.
    InferredMember,
    /// A binder the complete env interns and the unread one does not,
    /// outside a computation expression.
    Binder,
    /// An answer both give, differently. The subset property says there are
    /// none.
    Changed,
    /// A binder or expression type inside a computation expression.
    TypeInComputationExpression,
    /// A binder or expression type inside a declaration that carries an
    /// attribute (an `ATTRIBUTE_LIST` child), whose spelling the unread env
    /// no longer trusts: an upper bound on what that distrust costs, since a
    /// type declaration's attribute covers all its members.
    TypeUnderAttribute,
    /// Every other binder or expression type.
    OtherType,
}

fn inside(node: &SyntaxNode, kind: SyntaxKind, range: TextRange) -> bool {
    node.descendants()
        .filter(|n| n.kind() == kind)
        .any(|n| n.text_range().contains_range(range))
}

/// Whether some declaration with an attribute list encloses `range`.
fn under_attribute(node: &SyntaxNode, range: TextRange) -> bool {
    node.descendants()
        .filter(|n| n.text_range().contains_range(range))
        .any(|n| n.children().any(|c| c.kind() == SyntaxKind::ATTRIBUTE_LIST))
}

/// The `open`s of the file, each with its range and its target's last
/// segment.
fn opens(node: &SyntaxNode) -> Vec<(TextRange, String)> {
    node.descendants()
        .filter(|n| n.kind() == SyntaxKind::OPEN_DECL)
        .map(|n| {
            let last = n
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
                .filter(|t| t.kind() == SyntaxKind::IDENT_TOK)
                .last()
                .map(|t| t.text().trim_matches('`').to_string())
                .unwrap_or_default();
            (n.text_range(), last)
        })
        .collect()
}

/// The name of the innermost nested module enclosing `range`, if any.
fn enclosing_module(node: &SyntaxNode, range: TextRange) -> Option<String> {
    node.descendants()
        .filter(|n| {
            n.kind() == SyntaxKind::NESTED_MODULE_DECL && n.text_range().contains_range(range)
        })
        .last()
        .and_then(|m| {
            m.children()
                .find(|c| c.kind() == SyntaxKind::LONG_IDENT)
                .and_then(|li| {
                    li.descendants_with_tokens()
                        .filter_map(|e| e.into_token())
                        .filter(|t| t.kind() == SyntaxKind::IDENT_TOK)
                        .last()
                })
                .map(|t| t.text().trim_matches('`').to_string())
        })
}

/// What the unread env withdraws from `src`, by kind, or `None` where `src`
/// does not parse cleanly.
fn withdrawals(src: &str, complete: &AssemblyEnv, unread: &AssemblyEnv) -> Option<Vec<Withdrawn>> {
    let (Some((root, rc, ic)), Some((_, ru, iu))) = (analyse(src, complete), analyse(src, unread))
    else {
        return None;
    };
    let (c, u) = (answers(complete, &rc, &ic), answers(unread, &ru, &iu));
    let opens = opens(&root);
    let in_ce = |range| inside(&root, SyntaxKind::COMPUTATION_EXPR, range);
    let mut out = Vec::new();
    for (&(tag, range), answer) in &c.names {
        match u.names.get(&(tag, range)) {
            Some(theirs) if theirs == answer => continue,
            Some(_) => {
                out.push(Withdrawn::Changed);
                continue;
            }
            None => {}
        }
        if in_ce(range) {
            out.push(Withdrawn::InComputationExpression);
            continue;
        }
        if tag == 2 {
            out.push(Withdrawn::InferredMember);
            continue;
        }
        if tag == 3 {
            out.push(Withdrawn::Binder);
            continue;
        }
        let cause = ru.decline_site(range).map(|s| s.cause);
        if tag == 0 && cause == Some(DeclineCause::IncompleteAssemblies) {
            out.push(Withdrawn::OwnNameOpenedOver);
            // The declaration's range, from the complete env's answer.
            let decl = rc
                .resolution_at(range)
                .and_then(|res| rc.resolved_def(res))
                .map(|d| d.range);
            let own_module = decl.is_some_and(|decl| {
                let between: Vec<&(TextRange, String)> = opens
                    .iter()
                    .filter(|(o, _)| o.start() > decl.start() && o.end() <= range.start())
                    .collect();
                let module = enclosing_module(&root, decl);
                between.len() == 1 && module.as_deref() == Some(between[0].1.as_str())
            });
            if own_module {
                out.push(Withdrawn::OwnModuleOpened);
            }
        } else {
            out.push(Withdrawn::OtherName(
                cause.map_or("unrecorded", DeclineCause::label),
            ));
        }
    }
    for (complete_types, unread_types) in [
        (&c.binder_types, &u.binder_types),
        (&c.expr_types, &u.expr_types),
    ] {
        let types = complete_types
            .iter()
            .map(|(k, v)| (k.0, unread_types.get(k).map(|u| u == v)));
        for (range, kept) in types {
            match kept {
                Some(true) => continue,
                Some(false) => {
                    out.push(Withdrawn::Changed);
                    continue;
                }
                None => {}
            }
            out.push(if in_ce(range) {
                Withdrawn::TypeInComputationExpression
            } else if under_attribute(&root, range) {
                Withdrawn::TypeUnderAttribute
            } else {
                Withdrawn::OtherType
            });
        }
    }
    Some(out)
}

fn fs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            fs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "fs") {
            out.push(path);
        }
    }
}

/// Counts what the unread env withdraws over every `.fs` file under
/// `BORZOI_ORPHAN_CORPUS`, else `BORZOI_CORPUS` (a checkout of
/// dotnet/fsharp, which `nix develop` sets), and prints them by kind.
#[test]
#[ignore = "a one-off measurement over a corpus: run with --ignored --nocapture"]
fn orphan_withdrawals_by_kind() {
    let root = std::env::var_os("BORZOI_ORPHAN_CORPUS")
        .or_else(|| std::env::var_os("BORZOI_CORPUS"))
        .map(PathBuf::from)
        .expect("set BORZOI_ORPHAN_CORPUS or BORZOI_CORPUS to a directory of F#");
    let mut files = Vec::new();
    fs_files(&root, &mut files);
    let complete = AssemblyEnv::default();
    let unread = unread_empty();
    let mut counts: BTreeMap<Withdrawn, usize> = BTreeMap::new();
    let (mut analysed, mut panicked) = (0usize, 0usize);
    for path in &files {
        let Ok(src) = std::fs::read_to_string(path) else {
            continue;
        };
        // Resolution and inference recurse once per level of the tree, so
        // each file runs on a thread with the stack they need for any tree
        // the parser returns.
        let result = std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(WALK_STACK_BYTES)
                .spawn_scoped(scope, || withdrawals(&src, &complete, &unread))
                .expect("spawn a measuring thread")
                .join()
        });
        let Ok(kinds) = result else {
            eprintln!("panicked on {}", path.display());
            panicked += 1;
            continue;
        };
        let Some(kinds) = kinds else {
            continue;
        };
        analysed += 1;
        for k in kinds {
            *counts.entry(k).or_default() += 1;
        }
    }
    println!(
        "orphan withdrawals over {} ({analysed} of {} .fs files parse cleanly and were \
         analysed; {panicked} panicked):",
        root.display(),
        files.len()
    );
    for (kind, n) in &counts {
        println!("  {kind:?}: {n}");
    }
}
