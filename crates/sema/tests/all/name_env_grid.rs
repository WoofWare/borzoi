//! The **name-environment grid** (#1113): at the end of each program in a
//! closed table, every name FCS has in scope is used bare in expression, type
//! and pattern position, and each answer of ours is pinned beside FCS's.
//!
//! The other grids grade the names their source mentions. This one asks FCS
//! which names are in scope (`fcs-dump`'s `names-in-scope` op, which calls
//! `GetDeclarationListSymbols` with an empty partial name at the program's
//! end), appends one probe per name and position, and grades the probes with
//! the `uses` of FCS's project check. The completion list only supplies names:
//! it hides an entry a later one shadows, so what each name binds is read from
//! `uses`, never from the list.
//!
//! The table ([`PROGRAMS`]) crosses a plain module, a namespace a reference
//! also declares, a namespace holding project modules named `List`, `Map`,
//! `Option` and `Result`, `open System`, and the tier fixtures' enclosing
//! namespace with an explicit `open`. We resolve over FSharp.Core and the BCL's
//! `System.Runtime` (with its `netstandard` facade), plus a program's own
//! fixtures; FCS checks against the SDK's reference set, so a name only another
//! BCL assembly declares is one we cannot answer, and our answer there is
//! pinned as whatever it is.
//!
//! Each `(program, position, name)` has one line in
//! `tests/manifests/name_env_grid.txt`: what FCS binds there (`-` for nothing,
//! `binder` where the pattern binds a fresh name) and our verdict: `ok` for
//! FCS's symbol, `wrong:` and what we named, a decline with its guard and
//! tier, `deferred:no-claim` for a decline the census did not attribute to a
//! guard, `declined:opaque-binder` for a pattern name the walk leaves opaque
//! with no guard to name, or `denied`. Recording nothing for a bare name is a
//! claim, that nothing it could be is in scope, so it is `denied`, not a
//! decline; `denied:unread-assembly` where FCS binds a type of an assembly we
//! were not given. An `ok` holds for every record FCS has at the name, and for its
//! kind and arity as well as its full name ([`names_exactly`]), which a type
//! and its companion module share. The names a program lists and no probe
//! writes ([`writable`]) are pinned too, on its `(unwritten)` line.
//! Every `wrong` line is a contributor-first row of `tier_order_diff`'s
//! `KNOWN_DIVERGENCES` (#1778).
//!
//! Some things fail the run, whatever the manifest says: a program that lists
//! fewer names than [`PROGRAMS`] pins, so a shrinking list cannot be blessed
//! by regenerating it; an error FCS reports above the probes; a binder FCS
//! declares that the walk does not know; a binder of ours that does not
//! resolve to itself; and a denial of ours of a name FCS binds, in a use or as a
//! fresh variable, but for [`KNOWN_DENIALS`], which must each stay denied.

use std::path::Path;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::tier_corpus::deferred_verdict;
use crate::common::{
    NormalisedProjectUse, ensure_fsharp_core_dll, ensure_system_runtime_dll,
    ensure_tier_corpus_built, fixture_file, fixture_tree, invoke_fcs_dump_project_with_refs,
    invoke_fcs_dump_with_refs, parse_fcs_uses_project, unmodelled_project_binder_failures,
};
use crate::dotted_head_order_grid::errors;
use crate::unmodelled_contributor_grid::{agrees, env_of, render_fcs};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{
    AssemblyEnv, EntityHandle, ProjectFile, Resolution, ResolvedProject, SourceFile,
    SyntaxRecovery, qualified_names, resolve_project_files,
};

/// Which fixtures a program references beyond FSharp.Core and the BCL.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Refs {
    None,
    /// The tier corpus's two assemblies, contributor first.
    Tier,
}

/// One program: its name, its text up to the probes (ending inside a nested
/// `module Probe =` whose body the probes extend), the fixtures it references,
/// and how many names FCS lists at its end, at least.
struct Program {
    name: &'static str,
    text: &'static str,
    refs: Refs,
    names_at_least: usize,
}

/// The closed table.
const PROGRAMS: [Program; 5] = [
    Program {
        name: "plain-module",
        text: "module Plain\n\nmodule Probe =\n    let anchor = 0\n",
        refs: Refs::None,
        names_at_least: 298,
    },
    Program {
        name: "shared-namespace",
        text: "namespace System.Collections.Generic\n\nmodule Probe =\n    let anchor = 0\n",
        refs: Refs::None,
        names_at_least: 330,
    },
    Program {
        name: "project-modules",
        text: "namespace Proj\n\nmodule List =\n    let custom = 1\n\nmodule Map =\n    let custom = 1\n\n\
               module Option =\n    let custom = 1\n\nmodule Result =\n    let custom = 1\n\n\
               module Probe =\n    let anchor = 0\n",
        refs: Refs::None,
        names_at_least: 298,
    },
    Program {
        name: "open-system",
        text: "module OpenSystem\n\nopen System\n\nmodule Probe =\n    let anchor = 0\n",
        refs: Refs::None,
        names_at_least: 542,
    },
    Program {
        name: "tier",
        text: "namespace Tier.Enclosing\n\nopen Tier.Explicit\n\nmodule Probe =\n    let anchor = 0\n",
        refs: Refs::Tier,
        names_at_least: 618,
    },
];

/// FSharp.Core types we deny though FCS binds them: abbreviations of inline IL
/// types, which nothing in the env stands for (#1945).
const KNOWN_DENIALS: [&str; 4] = ["byref", "ilsigptr", "nativeptr", "voidptr"];

/// Where a probe writes the name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Position {
    Expr,
    Type,
    Pattern,
}

impl Position {
    const ALL: [Position; 3] = [Position::Expr, Position::Type, Position::Pattern];

    fn label(self) -> &'static str {
        match self {
            Position::Expr => "expr",
            Position::Type => "type",
            Position::Pattern => "pattern",
        }
    }

    /// The probe line for name number `i`, inside `module Probe`, and the
    /// byte offset in it where the name is written.
    fn line(self, i: usize, name: &str) -> (String, usize) {
        let (before, after) = match self {
            Position::Expr => (format!("    let probeE{i} = "), String::new()),
            Position::Type => (format!("    let probeT{i} (x : "), ") = x".to_string()),
            Position::Pattern => (
                format!("    let probeP{i} x = (match x with "),
                " -> 1 | _ -> 0)".to_string(),
            ),
        };
        (format!("{before}{name}{after}\n"), before.len())
    }
}

/// F#'s reserved words: a name the list holds that is one of these cannot be
/// written bare.
const KEYWORDS: &[&str] = &[
    "abstract",
    "and",
    "as",
    "assert",
    "base",
    "begin",
    "class",
    "default",
    "delegate",
    "do",
    "done",
    "downcast",
    "downto",
    "elif",
    "else",
    "end",
    "exception",
    "extern",
    "false",
    "finally",
    "fixed",
    "for",
    "fun",
    "function",
    "global",
    "if",
    "in",
    "inherit",
    "inline",
    "interface",
    "internal",
    "lazy",
    "let",
    "match",
    "member",
    "module",
    "mutable",
    "namespace",
    "new",
    "null",
    "of",
    "open",
    "or",
    "override",
    "private",
    "public",
    "rec",
    "return",
    "select",
    "sig",
    "static",
    "struct",
    "then",
    "to",
    "true",
    "try",
    "type",
    "upcast",
    "use",
    "val",
    "void",
    "when",
    "while",
    "with",
    "yield",
    "const",
    "asr",
    "land",
    "lor",
    "lsl",
    "lsr",
    "lxor",
    "mod",
    "break",
    "checked",
    "component",
    "constraint",
    "continue",
    "event",
    "external",
    "include",
    "mixin",
    "parallel",
    "process",
    "protected",
    "pure",
    "sealed",
    "tailcall",
    "trait",
    "virtual",
];

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '\'')
}

/// Whether `name`, as FCS's list spells it, can be written bare: an
/// identifier that is not a keyword, or one in double backticks (the list
/// escapes a name such as `not` that way), and not one of the probe's own
/// names. Written as the list spells it.
fn writable(name: &str) -> bool {
    let plain = is_identifier(name) && !KEYWORDS.contains(&name) && name != "_";
    let escaped = name
        .strip_prefix("``")
        .and_then(|n| n.strip_suffix("``"))
        .is_some_and(is_identifier);
    (plain || escaped) && !name.starts_with("probe") && name != "anchor"
}

/// The names FCS lists at the end of `program`'s text, split into those a
/// probe can write ([`writable`]) and the rest.
fn names_in_scope(program: &Program, refs: &[&Path]) -> (Vec<String>, Vec<String>) {
    // The op asks at the end of the file's last line, which is the indent of
    // `module Probe`'s body.
    let src = format!("{}    ", program.text);
    let path = fixture_file("name_env_grid", &src);
    let json = invoke_fcs_dump_with_refs("names-in-scope", &path, refs);
    let v: serde_json::Value = serde_json::from_str(&json).expect("names-in-scope JSON");
    assert_eq!(
        v["Errors"].as_array().expect("names-in-scope Errors").len(),
        0,
        "{}: {}",
        program.name,
        v["Errors"]
    );
    v["Names"]
        .as_array()
        .expect("names-in-scope answers Names")
        .iter()
        .map(|n| n.as_str().expect("a name is a string").to_string())
        .partition(|n| writable(n))
}

fn project(name: &str, src: &str) -> Vec<ProjectFile> {
    let p = parse(src);
    assert!(p.errors.is_empty(), "{name} does not parse: {:?}", p.errors);
    let recovery = SyntaxRecovery::of(&p);
    let file = SourceFile::Impl(ImplFile::cast(p.root).expect("impl file"));
    let qnofs = qualified_names(
        std::slice::from_ref(&file),
        &[std::path::PathBuf::from(name)],
    );
    vec![ProjectFile::new(
        file,
        qnofs.into_iter().next().expect("one file"),
        recovery,
    )]
}

fn span(start: usize, end: usize) -> TextRange {
    TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(end).unwrap().into(),
    )
}

/// Every program, every listed name, every position, graded against FCS and
/// pinned.
#[test]
fn every_name_in_scope_is_graded_against_fcs() {
    let fsharp_core = ensure_fsharp_core_dll();
    let sysrt = ensure_system_runtime_dll();
    let netstd = sysrt.parent().expect("ref dir").join("netstandard.dll");
    let mut failures = Vec::new();
    let mut entries = Vec::new();
    for program in &PROGRAMS {
        let fixtures: Vec<&Path> = match program.refs {
            Refs::None => vec![],
            Refs::Tier => {
                let (contributor, decoy) = ensure_tier_corpus_built();
                vec![contributor, decoy]
            }
        };
        let (names, unwritten) = names_in_scope(program, &fixtures);
        let listed = names.len() + unwritten.len();
        if listed < program.names_at_least {
            failures.push(format!(
                "{}: FCS lists {listed} names, fewer than the {} pinned",
                program.name, program.names_at_least
            ));
        }
        entries.push((format!("{}/(listed)", program.name), listed.to_string()));
        entries.push((format!("{}/(unwritten)", program.name), unwritten.join(" ")));

        let mut src = program.text.to_string();
        let mut sites = Vec::new();
        for (i, name) in names.iter().enumerate() {
            for position in Position::ALL {
                let (line, offset) = position.line(i, name);
                let at = src.len() + offset;
                sites.push((name.clone(), position, at, at + name.len()));
                src.push_str(&line);
            }
        }
        let file_name = format!("NameEnv_{}.fs", program.name.replace('-', "_"));
        let (_, written) = fixture_tree("name_env_grid", &[(file_name.as_str(), src.as_str())]);
        let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
        let json = invoke_fcs_dump_project_with_refs(&paths, &fixtures);
        let last_line = program.text.matches('\n').count() as u64;
        for (at, message) in errors(&json) {
            if at.as_ref().is_none_or(|(_, line)| *line <= last_line) {
                failures.push(format!("{}: FCS rejects {at:?}: {message}", program.name));
            }
        }
        let fcs = parse_fcs_uses_project(&json, &written);
        let uses = &fcs[0].uses;

        let mut dlls: Vec<&Path> = vec![fsharp_core.as_path(), sysrt.as_path(), netstd.as_path()];
        dlls.extend(&fixtures);
        let env: AssemblyEnv = env_of(&dlls);
        let given: Vec<String> = dlls
            .iter()
            .map(|dll| {
                dll.file_stem()
                    .expect("a DLL")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        let proj = resolve_project_files(&project(&file_name, &src), &env);
        let paths_owned: Vec<std::path::PathBuf> = written.iter().map(|(p, _)| p.clone()).collect();
        let rf = proj.file(0);
        failures.extend(unmodelled_project_binder_failures(
            program.name,
            &proj,
            &written,
            &fcs,
        ));
        for (name, position, start, end) in sites {
            let at = |u: &&NormalisedProjectUse| u.start == start && u.end == end;
            let used: Vec<&NormalisedProjectUse> = uses
                .iter()
                .filter(at)
                .filter(|u| !u.is_from_definition)
                .collect();
            let defined = uses.iter().filter(at).find(|u| u.is_from_definition);
            let fcs_shown = if used.is_empty() {
                if defined.is_some() { "binder" } else { "-" }.to_string()
            } else {
                // FCS records a constructor call's type and constructor at one
                // range; every record there is shown.
                let mut shown: Vec<String> = used.iter().map(|u| render(u)).collect();
                shown.sort();
                shown.dedup();
                shown.join("+")
            };
            let key = format!("{}/{}/{name}", program.name, position.label());
            let range = span(start, end);
            let res = rf.resolution_at(range);
            let binds_here = rf.defs().any(|d| d.range == range);
            let to_itself = res
                .and_then(|r| rf.resolved_def(r))
                .is_some_and(|d| d.range == range);
            if binds_here && !to_itself {
                failures.push(format!("{key}: our binder here resolves to {res:?}"));
            }
            let known_denial = position == Position::Type && KNOWN_DENIALS.contains(&name.as_str());
            let ours = match res {
                Some(Resolution::Deferred(_)) => deferred_verdict(rf.decline_site(range)),
                None if rf.decline_site(range).is_some() => {
                    deferred_verdict(rf.decline_site(range))
                }
                None if rf.opaque_binders().contains(&range) => {
                    "declined:opaque-binder".to_string()
                }
                Some(Resolution::Unresolved) | None => {
                    let unread = !used.is_empty()
                        && used.iter().all(|u| {
                            u.decl.is_none()
                                && u.assembly.as_ref().is_some_and(|a| !given.contains(a))
                        });
                    if unread {
                        "denied:unread-assembly".to_string()
                    } else {
                        if (!used.is_empty() || defined.is_some()) && !known_denial {
                            failures.push(format!("{key}: we deny it, FCS binds {fcs_shown}"));
                        }
                        "denied".to_string()
                    }
                }
                Some(r) => {
                    // A fresh pattern binder: FCS defines the name at the
                    // site, and so must we.
                    let binds_itself = used.is_empty()
                        && defined.is_some()
                        && rf.resolved_def(r).is_some_and(|d| d.range == range);
                    let names_every_use = !used.is_empty()
                        && used
                            .iter()
                            .all(|u| names_exactly(&env, &proj, &paths_owned, r, &normalised(u)));
                    if binds_itself || names_every_use {
                        "ok".to_string()
                    } else {
                        format!("wrong:{}", our_target(&env, &proj, r))
                    }
                }
            };
            if known_denial && ours != "denied" {
                failures.push(format!(
                    "{key}: no longer denied but {ours}: correct the list"
                ));
            }
            entries.push((key, format!("fcs={fcs_shown} ours={ours}")));
        }
    }
    let manifest = Manifest::from_keyed(entries).expect("name-env manifest entries");
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    check_manifest(
        "name_env_grid",
        &manifest,
        &regenerate("name_env_grid::every_name_in_scope"),
    );
}

/// FCS's record, as `render_fcs` spells it, with its full name
/// [`normalised`], naming the symbol by its declaring entity and name where
/// FCS gives no full name (an empty one included), and with the arity of a
/// generic type.
fn render(u: &NormalisedProjectUse) -> String {
    let shown = render_fcs(Some(&normalised(u)));
    match arity_of(u) {
        None | Some(0) => shown,
        Some(n) => format!("{shown}`{n}"),
    }
}

/// How many type parameters the type `u` names has: a constructor's is its
/// declaring type's, and `None` for anything but a type.
fn arity_of(u: &NormalisedProjectUse) -> Option<usize> {
    if u.is_constructor {
        let (_, arity) = u.declaring_path.as_ref()?.last()?;
        return Some(*arity);
    }
    (u.kind.as_deref() == Some("type"))
        .then_some(u.generic_arity)
        .flatten()
}

/// Whether our answer `res` names exactly FCS's record `u`: the same
/// declaration by place and full name ([`agrees`]), and, for one in an
/// assembly, of the same kind and arity, which a full name does not say.
fn names_exactly(
    env: &AssemblyEnv,
    proj: &ResolvedProject,
    paths: &[std::path::PathBuf],
    res: Resolution,
    u: &NormalisedProjectUse,
) -> bool {
    let same_sort = match res {
        Resolution::Entity(h) if env.is_module(h) => u.kind.as_deref() == Some("module"),
        Resolution::Entity(h) => arity_of(u) == Some(env.entity(h).generic_parameters.len()),
        Resolution::Member { .. } => {
            !u.is_constructor && matches!(u.kind.as_deref(), Some("member" | "field"))
        }
        _ => true,
    };
    same_sort && agrees(env, proj, paths, 0, res, u)
}

/// `u` with a full name we can compare: FCS escapes a name such as `not` in
/// its full name (``Operators.``not`` ``), which the name itself is not, so
/// each segment's double backticks are dropped; and where FCS gives no full
/// name, its declaring entity's path and the name stand in.
fn normalised(u: &NormalisedProjectUse) -> NormalisedProjectUse {
    let full_name = match u.full_name.as_deref() {
        Some(full) if !full.is_empty() => full
            .split('.')
            .map(|seg| {
                seg.strip_prefix("``")
                    .and_then(|s| s.strip_suffix("``"))
                    .unwrap_or(seg)
            })
            .collect::<Vec<_>>()
            .join("."),
        _ => u
            .declaring_path
            .iter()
            .flatten()
            .map(|(n, _)| n.as_str())
            .chain(std::iter::once(u.name.as_str()))
            .collect::<Vec<_>>()
            .join("."),
    };
    NormalisedProjectUse {
        full_name: Some(full_name),
        ..u.clone()
    }
}

/// What we committed, spelt for a `wrong:` line.
fn our_target(env: &AssemblyEnv, proj: &ResolvedProject, res: Resolution) -> String {
    let sort = |h: EntityHandle| match env.entity(h).generic_parameters.len() {
        _ if env.is_module(h) => "module".to_string(),
        0 => "type".to_string(),
        n => format!("type`{n}"),
    };
    match res {
        Resolution::Entity(h) => format!(
            "{}:{}:{}",
            env.entity(h).assembly.name,
            env.entity_full_name(h),
            sort(h)
        ),
        Resolution::Member { parent, idx } => format!(
            "{}:{}.{}",
            env.entity(parent).assembly.name,
            env.entity_full_name(parent),
            env.member_display_name(parent, idx)
        ),
        Resolution::UnionCase { union, case } => format!(
            "{}:{}.{}",
            env.entity(union).assembly.name,
            env.entity_full_name(union),
            env.union_case_name(union, case)
        ),
        Resolution::Item(_) | Resolution::EarlierFileType { .. } | Resolution::Local(_) => {
            match proj.file(0).resolved_def(res) {
                Some(d) => format!("file:{}", usize::from(d.range.start())),
                None => format!("{res:?}"),
            }
        }
        Resolution::Deferred(_) | Resolution::Unresolved => unreachable!("not a commit"),
    }
}
