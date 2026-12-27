//! **Static overloads from elsewhere** (#2114): a type-qualified path
//! `T.Tail` names the type's own static `Tail`, but F#'s lookup of `Tail` in
//! `T` also reaches its bases' members of the name and the static extensions
//! of `T` in scope, and its overload resolution may pick one of them.
//!
//! [`crate::common::static_overload_corpus`] plants a chain per cell — C# or
//! F#, the other member one or two levels up, a method, property or field of
//! the derived type beside a base's static or instance method (of another
//! signature, of the same one, of none or of two arguments), property
//! (plain or indexed) or field, at each accessibility; a level between that
//! declares the name, of each kind, hiding the base's method or not; each
//! combination of the type's own and the base's property accessors;
//! signatures that differ only in a unit of measure; and a static method,
//! property, field or event beside an extension method or property of the
//! name, opened or not, and an extension method of the name at each place
//! F# looks for one ([`static_overload_corpus::PlaceCell`]) — and calls
//! `Tail` from a top-level module and from a class deriving from the cell's
//! type, with the derived method's argument and, where another method of the
//! name takes another, with that one's, and reads and writes a property whose
//! accessors vary.
//!
//! Beside them stand the C#-style extension facts
//! ([`static_overload_corpus::FactProbe`]): a C#-style extension written in
//! C#, in F#, as a C# 14 extension block, in the probe file and brought by
//! `open type`, against a call qualified by the type it extends, with its own
//! argument, the receiver passed first, as a value, generic and
//! property-like, beside a static of the type's own of its name or not. FCS
//! must bind none of those to the extension, which the test asserts row by
//! row: it is why a C#-style extension is read as reachable from an instance
//! alone. The instance call and the call through the container, which do
//! reach it, are graded beside them.
//!
//! Each call is held to FCS, **certain-implies-exact**, on both surfaces the
//! LSP answers a member from: the resolver's record over the whole path, and
//! inference's member resolution at the member's name. Wherever either names
//! a member, FCS must report that member's declaring type for the call; a
//! commit at a call FCS rejects (an error on its line) claims nothing FCS
//! contradicts. What each call answers is pinned in
//! `tests/manifests/static_overload_grid.txt`, so a cell that starts or stops
//! committing is a reviewed change. Every binder FCS declares in a probe
//! must be one the walk knows (`unmodelled_binder_failures`), as on every
//! FCS-graded grid.

use std::collections::{BTreeSet, HashMap};

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::static_overload_corpus::{self, Call};
use crate::common::{
    ensure_fsharp_core_dll, ensure_static_overload_corpus_built, ensure_system_runtime_dll,
    fixture_file, invoke_fcs_dump_with_refs, oracle_binders, parse_fcs_types_with_errors,
    parse_fcs_uses, unmodelled_binder_failures,
};
use borzoi_assembly::Ecma335Assembly;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::{
    AssemblyEnv, PrecedingTypes, ProjectItems, Resolution, SyntaxRecovery, infer_file, resolve_file,
};

/// The surfaces whose every answer must be FCS's: both.
const GATED: &[&str] = &["resolve", "infer"];

fn span(start: usize, end: usize) -> TextRange {
    TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(end).unwrap().into(),
    )
}

/// The compiled name of the type a member is declared in, without its
/// generic arity suffix. Every member a call names is its `member`, and a
/// level declares at most one, so the member is the one its type declares.
fn declaring(env: &AssemblyEnv, member: &str, res: Option<Resolution>) -> Option<String> {
    match res {
        Some(Resolution::Member { parent, idx }) => {
            assert_eq!(
                env.member_display_name(parent, idx),
                member,
                "the member of {} named by a probe",
                env.entity(parent).name
            );
            let chain = env
                .enclosing_chain_from_root(parent)
                .expect("a resolved entity is the env's own");
            let path = chain.iter().map(|&h| {
                let e = env.entity(h);
                (e.name.clone(), e.generic_parameters.len())
            });
            Some(identity(&env.entity(parent).assembly.name, path))
        }
        _ => None,
    }
}

/// A declaration as both sides name it: its assembly, and each entity it is
/// declared in, outermost first, by compiled name (arity suffix dropped) and
/// generic arity. Two cells' types may share a name in two assemblies, or a
/// module and a type theirs.
fn identity(assembly: &str, path: impl Iterator<Item = (String, usize)>) -> String {
    let path: Vec<String> = path
        .map(|(name, arity)| match arity {
            0 => name,
            n => format!("{name}`{n}"),
        })
        .collect();
    format!("{assembly}:{}", path.join("."))
}

#[test]
fn a_static_commits_only_where_fcs_binds_it() {
    let (cs_dll, fs_dll) = ensure_static_overload_corpus_built();
    let runtime = std::fs::read(ensure_system_runtime_dll()).expect("read System.Runtime.dll");
    let core = std::fs::read(ensure_fsharp_core_dll()).expect("read FSharp.Core.dll");
    let cs = std::fs::read(cs_dll).expect("read the C# fixture");
    let fs = std::fs::read(fs_dll).expect("read the F# fixture");
    let views = [
        Ecma335Assembly::parse(&runtime).expect("parse System.Runtime.dll"),
        Ecma335Assembly::parse(&core).expect("parse FSharp.Core.dll"),
        Ecma335Assembly::parse(&cs).expect("parse the C# fixture"),
        Ecma335Assembly::parse(&fs).expect("parse the F# fixture"),
    ];
    let env = AssemblyEnv::from_views(&views).expect("build the AssemblyEnv");
    let cells = static_overload_corpus::corpus();

    let mut entries: Vec<String> = Vec::new();
    let mut wrong: Vec<String> = Vec::new();
    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    let mut fcs_bound = 0usize;
    let mut binder_failures: Vec<String> = Vec::new();
    let mut errors_seen = 0usize;
    let places = static_overload_corpus::place_cells();
    let facts = static_overload_corpus::fact_probes();
    let mut never_checked = 0usize;
    let probes = static_overload_corpus::probe_sources(&cells)
        .into_iter()
        .chain(places.iter().map(|cell| cell.probe_source()))
        .chain(facts.iter().map(|probe| probe.probe_source()));
    for (src, calls) in probes {
        let parsed = parse(&src);
        assert!(
            parsed.errors.is_empty(),
            "the static-overload probe must parse: {:?}",
            parsed.errors
        );
        let recovery = SyntaxRecovery::of(&parsed);
        let file = ImplFile::cast(parsed.root).expect("an impl file");
        let resolved = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
        let inferred = infer_file(&file, &resolved, &env, &PrecedingTypes::default());

        let path = fixture_file("static_overload", &src);
        let refs = [cs_dll, fs_dll];
        let uses = parse_fcs_uses(&invoke_fcs_dump_with_refs("uses", &path, &refs), &src);
        // Every binder FCS declares in the probe is one the walk knows.
        binder_failures.extend(unmodelled_binder_failures(
            "static_overload probe",
            &src,
            &resolved,
            &oracle_binders(&uses),
        ));
        let (_, errors) =
            parse_fcs_types_with_errors(&invoke_fcs_dump_with_refs("types", &path, &refs), &src);
        let error_lines: BTreeSet<u32> = errors.iter().map(|e| e.line).collect();
        errors_seen += error_lines.len();

        for call in &calls {
            let Call {
                path_start,
                path_end,
                line,
                ..
            } = *call;
            // FCS reports the member over the whole path, named by its last
            // segment.
            let fcs: BTreeSet<String> = uses
                .iter()
                .filter(|u| {
                    !u.is_from_definition
                        && u.name == call.member
                        && u.end == path_end
                        && u.start >= path_start
                })
                .filter_map(|u| {
                    let path = u.declaring_path.as_ref()?.iter().map(|(name, arity)| {
                        let name = match name.rsplit_once('`') {
                            Some((head, suffix)) if suffix.parse::<usize>().is_ok() => head,
                            _ => name,
                        };
                        (name.to_string(), *arity)
                    });
                    Some(identity(u.assembly.as_deref()?, path))
                })
                .collect();
            if !fcs.is_empty() {
                fcs_bound += 1;
            }
            // A C#-style extension is never a type-qualified call's binding:
            // what reading it as reachable from an instance alone rests on.
            if let Some(container) = call.never {
                never_checked += 1;
                for d in &fcs {
                    let (_, path) = d.split_once(':').expect("an identity");
                    assert!(
                        !path.split('.').any(|segment| segment == container),
                        "{}: FCS binds the C#-style extension {d}",
                        call.label()
                    );
                }
            }
            let ill_typed = error_lines.contains(&line);
            let surfaces = [
                (
                    "resolve",
                    declaring(
                        &env,
                        call.member,
                        resolved.resolution_at(span(path_start, path_end)),
                    ),
                ),
                (
                    "infer",
                    declaring(
                        &env,
                        call.member,
                        inferred.member_resolution_at(span(path_end - call.member.len(), path_end)),
                    ),
                ),
            ];
            let mut verdicts = Vec::new();
            for (surface, ours) in surfaces {
                let verdict = match &ours {
                    None => "decline".to_string(),
                    Some(d) if fcs.contains(d) => "commit".to_string(),
                    Some(d) if fcs.is_empty() && ill_typed => format!("commit {d} (ill-typed)"),
                    Some(d) => {
                        if GATED.contains(&surface) {
                            wrong.push(format!(
                                "  {} [{surface}]: we name {d}, FCS {:?}{}",
                                call.label(),
                                fcs,
                                if ill_typed { " (ill-typed)" } else { "" }
                            ));
                        }
                        format!("WRONG {d}")
                    }
                };
                *counts
                    .entry(if ours.is_some() { "commit" } else { "decline" })
                    .or_default() += 1;
                verdicts.push(format!("{surface} {verdict}"));
            }
            let fcs_shown = if fcs.is_empty() {
                "-".to_string()
            } else {
                fcs.iter().cloned().collect::<Vec<_>>().join("|")
            };
            entries.push(format!(
                "{} | fcs {fcs_shown}{} | {}",
                call.label(),
                if ill_typed { " (error)" } else { "" },
                verdicts.join(" | ")
            ));
        }
    }
    // Non-vacuity of the fact rows: every type-qualified row ran.
    let never_rows = facts
        .iter()
        .flat_map(|probe| &probe.rows)
        .filter(|row| row.never.is_some())
        .count();
    assert!(
        never_rows > 0 && never_checked == never_rows,
        "{never_checked} of {never_rows} type-qualified C#-style rows were checked"
    );
    // Non-vacuity of the error clause: the grid calls inaccessible and
    // mismatched members on purpose, so a check reporting no error is an
    // oracle not reporting.
    assert!(
        errors_seen > 0,
        "the types oracle reported no error for probes that make ill-typed calls"
    );
    println!(
        "static-overload grid: {} calls, {fcs_bound} FCS-bound; {} commits, {} declines over two surfaces",
        entries.len(),
        counts.get("commit").copied().unwrap_or(0),
        counts.get("decline").copied().unwrap_or(0),
    );
    assert!(
        binder_failures.is_empty(),
        "binders FCS declares that the walk does not know:\n{}",
        binder_failures.join("\n")
    );
    assert!(
        wrong.is_empty(),
        "{} wrong targets against FCS:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    // Non-vacuity: a grid that commits nothing passes the gate above.
    assert!(
        counts.get("commit").copied().unwrap_or(0) > 0 && fcs_bound > 0,
        "the grid committed nothing, or FCS bound nothing: fixture or probe broken?"
    );
    let manifest = Manifest::from_entries(entries).expect("manifest entries");
    check_manifest(
        "static_overload_grid",
        &manifest,
        &regenerate("static_overload_grid::a_static_commits_only_where_fcs_binds_it"),
    );
}
