//! The **same-name reference differential**: two referenced assemblies of one
//! simple name, read through the env [`build_env_from_dll_paths`] builds (its
//! version unification included) and checked by FCS against the **raw**
//! reference list, in the order the list gives them.
//!
//! The env drops a lower version of a same-named, same-token reference
//! (`unified_reference_keep_mask`). Nothing else compares that rule with the
//! compiler: `alias_resolve_through_diff` hands FCS only what the env kept, so
//! a wrong drop there is invisible. Here FCS is given both DLLs, so a type the
//! compiler binds through the dropped one, or a type we serve that the
//! compiler cannot reach, is a finding.
//!
//! The grid ([`configs`]) is closed: {lower first, higher first} x
//! {different versions, equal versions} x {same token, differing tokens},
//! plus a lower-version reference assembly beside a higher implementation, in
//! both orders. Each side declares a type of its own (`Shared.OnlyLow`,
//! `Shared.OnlyHigh`) and a type both declare (`Shared.Both`), whose static
//! member (`FromLow`, `FromHigh`) says which side's `Both` a name reached.
//! "Low" and "high" name the sides; under equal versions they share a version.
//! Same-token sides are unsigned; differing-token sides are public-signed with
//! two framework keys.
//!
//! What FCS does (FSharp.Compiler.Service as `fcs-dump` pins it, checking
//! with exactly these references; `fsc` itself is not run): in every
//! cell it binds the simple name to the first DLL of that name in the list,
//! whatever the versions, tokens or reference-assembly marking, and reports
//! FS0039 for a type only the second declares. The env keeps the highest
//! version, and both sides of equal versions or differing tokens, so it
//! serves the second side's own type wherever it keeps that side: the cells
//! in [`KNOWN_WRONG`].
//!
//! Four checks ride on every run:
//!
//! - **certain-implies-exact**: where we serve an answer, FCS records the same
//!   symbol, read from the side FCS bound (FCS names an assembly by its simple
//!   name, which both sides share, so a served entity's DLL is held to the
//!   side whose own type FCS resolves), save the cells pinned in
//!   [`KNOWN_WRONG`];
//! - **must-commit controls** ([`MUST_COMMIT`]), so the grid cannot pass by
//!   declining everything;
//! - **a planted fault**: an env built as if the mask kept the *lowest*
//!   version must be caught in a higher-first, different-version, same-token
//!   cell that the real env gets right, so the grid cannot pass by agreeing
//!   with whatever the mask does;
//! - an exact **manifest** of both answers per cell, with the reference order
//!   and the DLLs the env kept
//!   (`tests/manifests/same_name_unification_diff.txt`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use borzoi::assembly_cache::{AssemblyCache, DoubtedDlls};
use borzoi::handlers::served_resolution_with_range;
use borzoi::observed::Unobserved;
use borzoi::semantic::{DllCache, build_env_from_dll_paths};
use borzoi_cst::syntax::{TextRange, TextSize};
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};
use borzoi_sema::{AssemblyEnv, Resolution, infer_project, resolve_project_files};
use tempfile::TempDir;

use crate::alias_resolve_through_diff::{agrees, base_refs, project_files};
use crate::common::inheritdoc_oracle::oracle;
use crate::common::{
    FileUses, NormalisedProjectUse, OracleRefScope, ensure_system_runtime_dll,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};

/// Which of the two same-named assemblies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Side {
    Low,
    High,
}

impl Side {
    fn word(self) -> &'static str {
        match self {
            Side::Low => "Low",
            Side::High => "High",
        }
    }
}

/// How the two sides are signed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Tokens {
    /// Both unsigned: the same (absent) token.
    Same,
    /// Each public-signed with a different framework key.
    Differ,
}

/// One built `Shared.dll`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Dll {
    side: Side,
    version: &'static str,
    /// Public-signed with this framework DLL's key, or unsigned.
    key: Option<&'static str>,
    /// Carries `[ReferenceAssembly]`.
    reference_assembly: bool,
}

impl Dll {
    fn dir(&self) -> String {
        format!(
            "{}-{}-{}{}",
            self.side.word(),
            self.version,
            self.key.unwrap_or("unsigned"),
            if self.reference_assembly { "-ref" } else { "" }
        )
    }

    fn source(&self) -> String {
        let side = self.side.word();
        let refasm = if self.reference_assembly {
            "[assembly: System.Runtime.CompilerServices.ReferenceAssembly]\n"
        } else {
            ""
        };
        format!(
            "[assembly: System.Reflection.AssemblyVersion(\"{}\")]\n{refasm}\
             namespace Shared\n{{\n    \
             public class Only{side} {{ }}\n    \
             public class Both {{ public static int From{side}() => 0; }}\n}}\n",
            self.version
        )
    }
}

/// One reference set: the two sides, in reference order.
struct Config {
    name: String,
    /// The two `Shared.dll`s, in the order both lists give them.
    order: [Dll; 2],
}

const LOW_VERSION: &str = "1.0.0.0";
const HIGH_VERSION: &str = "2.0.0.0";
/// The framework DLLs whose public keys sign the differing-token sides.
const LOW_KEY: &str = "netstandard";
const HIGH_KEY: &str = "System.Runtime";

/// The closed grid.
fn configs() -> Vec<Config> {
    let mut out = Vec::new();
    for versions in ["differ-version", "equal-version"] {
        for tokens in [Tokens::Same, Tokens::Differ] {
            let (low_key, high_key) = match tokens {
                Tokens::Same => (None, None),
                Tokens::Differ => (Some(LOW_KEY), Some(HIGH_KEY)),
            };
            let low = Dll {
                side: Side::Low,
                version: LOW_VERSION,
                key: low_key,
                reference_assembly: false,
            };
            let high = Dll {
                side: Side::High,
                version: if versions == "differ-version" {
                    HIGH_VERSION
                } else {
                    LOW_VERSION
                },
                key: high_key,
                reference_assembly: false,
            };
            let token_word = match tokens {
                Tokens::Same => "same-token",
                Tokens::Differ => "differ-token",
            };
            out.push(Config {
                name: format!("low-first {versions} {token_word}"),
                order: [low, high],
            });
            out.push(Config {
                name: format!("high-first {versions} {token_word}"),
                order: [high, low],
            });
        }
    }
    let low_ref = Dll {
        side: Side::Low,
        version: LOW_VERSION,
        key: None,
        reference_assembly: true,
    };
    let high = Dll {
        side: Side::High,
        version: HIGH_VERSION,
        key: None,
        reference_assembly: false,
    };
    out.push(Config {
        name: "low-first refasm-beside-impl".to_string(),
        order: [low_ref, high],
    });
    out.push(Config {
        name: "high-first refasm-beside-impl".to_string(),
        order: [high, low_ref],
    });
    out
}

/// One probe file: a single use whose last segment is graded.
struct Probe {
    name: &'static str,
    src: String,
    /// The graded identifier's range.
    at: TextRange,
}

fn probes() -> Vec<Probe> {
    let make = |name: &'static str, module: &str, body: &str, ident: &str| {
        let src = format!("module {module}\n\n{body}\n");
        let start = src.rfind(ident).expect("probe names its identifier");
        let at = TextRange::new(
            TextSize::from(u32::try_from(start).unwrap()),
            TextSize::from(u32::try_from(start + ident.len()).unwrap()),
        );
        Probe { name, src, at }
    };
    vec![
        make(
            "OnlyLow",
            "PLow",
            "let f (x: Shared.OnlyLow) = ignore x",
            "OnlyLow",
        ),
        make(
            "OnlyHigh",
            "PHigh",
            "let f (x: Shared.OnlyHigh) = ignore x",
            "OnlyHigh",
        ),
        make("Both", "PBoth", "let f (x: Shared.Both) = ignore x", "Both"),
        make(
            "FromLow",
            "PFromLow",
            "let v = Shared.Both.FromLow ()",
            "FromLow",
        ),
        make(
            "FromHigh",
            "PFromHigh",
            "let v = Shared.Both.FromHigh ()",
            "FromHigh",
        ),
    ]
}

/// Cells (`config probe`) where we serve an answer FCS does not give, each
/// with the issue tracking it. A pinned cell that stops being wrong fails
/// until its pin goes.
///
/// - #1530: FCS binds a simple name to the first DLL of that name in the
///   reference list, whatever the versions and tokens; the env keeps the
///   highest version (and both sides of differing tokens).
const KNOWN_WRONG: &[(&str, &str)] = &[
    ("low-first differ-version same-token OnlyHigh", "#1530"),
    ("low-first differ-version same-token FromHigh", "#1530"),
    ("low-first differ-version same-token Both", "#1530"),
    ("low-first differ-version differ-token OnlyHigh", "#1530"),
    ("high-first differ-version differ-token OnlyLow", "#1530"),
    ("low-first equal-version same-token OnlyHigh", "#1530"),
    ("high-first equal-version same-token OnlyLow", "#1530"),
    ("low-first equal-version differ-token OnlyHigh", "#1530"),
    ("high-first equal-version differ-token OnlyLow", "#1530"),
    ("low-first refasm-beside-impl OnlyHigh", "#1530"),
    ("low-first refasm-beside-impl FromHigh", "#1530"),
    ("low-first refasm-beside-impl Both", "#1530"),
];

/// Cells that must serve FCS's answer, so the grid cannot pass by declining
/// everything: the first side's own type wherever we keep it, and its `Both`
/// member where the mask leaves one `Shared`.
const MUST_COMMIT: &[&str] = &[
    "high-first differ-version same-token OnlyHigh",
    "high-first differ-version same-token FromHigh",
    "high-first differ-version same-token Both",
    "low-first differ-version differ-token OnlyLow",
    "high-first differ-version differ-token OnlyHigh",
    "low-first equal-version same-token OnlyLow",
    "high-first equal-version same-token OnlyHigh",
    "low-first equal-version differ-token OnlyLow",
    "high-first equal-version differ-token OnlyHigh",
    "high-first refasm-beside-impl OnlyHigh",
    "high-first refasm-beside-impl FromHigh",
];

/// FCS's record at exactly `at`, if any.
fn fcs_record(fu: &FileUses, at: TextRange) -> Vec<&NormalisedProjectUse> {
    fu.uses
        .iter()
        .filter(|u| {
            !u.is_from_definition
                && u.end == usize::from(at.end())
                && u.start <= usize::from(at.start())
        })
        .collect()
}

/// FCS's record, or the numbers of the errors it reported in the file.
fn render_fcs(u: Option<&NormalisedProjectUse>, fu: &FileUses) -> String {
    match u {
        None if !fu.errors.is_empty() => {
            let numbers: Vec<String> = fu
                .errors
                .iter()
                .map(|e| format!("FS{:04}", e.error_number))
                .collect();
            format!("error {}", numbers.join(","))
        }
        None => "-".to_string(),
        Some(u) => format!(
            "{}:{}:{}",
            u.assembly.as_deref().unwrap_or("?"),
            u.full_name.as_deref().unwrap_or("?"),
            u.kind.as_deref().unwrap_or("?")
        ),
    }
}

fn render_ours(env: &AssemblyEnv, res: Resolution) -> String {
    match res {
        Resolution::Entity(h) => format!(
            "{}:{}:type",
            env.entity(h).assembly.name,
            env.entity_full_name(h)
        ),
        Resolution::Member { parent, idx } => format!(
            "{}:{}.{}:member",
            env.entity(parent).assembly.name,
            env.entity_full_name(parent),
            env.member_display_name(parent, idx)
        ),
        other => format!("{other:?}"),
    }
}

/// One graded cell.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Verdict {
    Decline,
    Agree,
    Wrong(String),
}

/// Grade every probe under one env against FCS's answer for the raw list.
///
/// FCS names an entity by assembly *name*, which both sides share, so an
/// answer that names FCS's symbol must also come from the side FCS bound,
/// `fcs_side`: `side_of` maps a served entity's DLL to its side.
fn grade(
    env: &AssemblyEnv,
    files: &[borzoi_sema::ProjectFile],
    probes: &[Probe],
    fcs: &[FileUses],
    written: &[(PathBuf, String)],
    fcs_side: Side,
    side_of: &dyn Fn(&Path) -> Option<Side>,
) -> Vec<(Verdict, String)> {
    let resolved = resolve_project_files(files, env);
    let inferred = infer_project(files, &resolved, env);
    probes
        .iter()
        .enumerate()
        .map(|(idx, probe)| {
            let fu = fcs
                .iter()
                .find(|f| f.path.file_name() == written[idx].0.file_name())
                .unwrap_or_else(|| panic!("no FCS uses for {}", probe.name));
            let rf = resolved.file(idx);
            let recs = fcs_record(fu, probe.at);
            let theirs = render_fcs(recs.first().copied(), fu);
            let byte = usize::from(probe.at.start()) + usize::from(probe.at.len()) / 2;
            let verdict = match served_resolution_with_range(rf, inferred.file(idx), byte) {
                None | Some((_, Resolution::Deferred(_) | Resolution::Unresolved)) => {
                    Verdict::Decline
                }
                Some((_, res)) => {
                    let entity = match res {
                        Resolution::Entity(h) => Some(h),
                        Resolution::Member { parent, .. } => Some(parent),
                        _ => None,
                    };
                    let ours_side = entity.and_then(|h| env.assembly_path(h)).and_then(side_of);
                    if !recs.is_empty() && recs.iter().all(|u| agrees(env, rf, res, u)) {
                        match ours_side {
                            Some(side) if side == fcs_side => Verdict::Agree,
                            side => Verdict::Wrong(format!(
                                "{} from {}",
                                render_ours(env, res),
                                side.map_or("no DLL of the name", Side::word)
                            )),
                        }
                    } else {
                        Verdict::Wrong(render_ours(env, res))
                    }
                }
            };
            (verdict, theirs)
        })
        .collect()
}

/// Every probe under every same-name reference set: we serve FCS's answer for
/// the raw reference list or decline, a mask keeping the lowest version is
/// caught, and both answers are pinned.
#[test]
fn same_named_references_agree_with_fcs_given_the_raw_list() {
    let root = TempDir::new().unwrap();
    let runtime = ensure_system_runtime_dll();
    let configs = configs();

    // Build every distinct DLL once.
    let mut dlls: BTreeMap<Dll, PathBuf> = BTreeMap::new();
    {
        let mut oracle = oracle().lock().unwrap();
        for dll in configs.iter().flat_map(|c| c.order) {
            if dlls.contains_key(&dll) {
                continue;
            }
            let out = root.path().join(dll.dir());
            let built = match dll.key {
                None => oracle.compile(
                    &dll.source(),
                    "Shared",
                    &out,
                    std::slice::from_ref(&runtime),
                ),
                Some(key) => oracle.compile_signed(
                    &dll.source(),
                    "Shared",
                    &out,
                    std::slice::from_ref(&runtime),
                    &runtime.with_file_name(format!("{key}.dll")),
                ),
            }
            .unwrap_or_else(|e| panic!("{} does not compile: {e:#?}", dll.dir()));
            dlls.insert(dll, built);
        }
    }

    let probes = probes();
    let src_dir = root.path().join("src");
    fs::create_dir_all(&src_dir).unwrap();
    let written: Vec<(PathBuf, String)> = probes
        .iter()
        .map(|p| {
            let path = src_dir.join(format!("{}.fs", p.name));
            fs::write(&path, &p.src).unwrap();
            (path, p.src.clone())
        })
        .collect();
    let files = project_files(&written);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let cache = AssemblyCache::disabled();
    let observer = Unobserved::Harness.dated_observer();
    let build = |refs: &[PathBuf]| {
        let installed: std::collections::HashSet<PathBuf> = refs.iter().cloned().collect();
        build_env_from_dll_paths(
            refs.iter().map(PathBuf::as_path),
            DllCache::Used {
                cache: &cache,
                installed: &installed,
                doubted: &DoubtedDlls::default(),
                mounts: &borzoi::vfs::Mounts::default(),
            },
            &observer,
        )
    };

    let mut failures = Vec::new();
    let mut entries = Vec::new();
    let mut planted_caught = false;
    let mut agreed: Vec<String> = Vec::new();
    for config in &configs {
        let shared: Vec<&Path> = config.order.iter().map(|d| dlls[d].as_path()).collect();
        let mut refs = base_refs();
        refs.extend(shared.iter().map(|p| p.to_path_buf()));
        let (env, kept) = build(&refs);
        let kept_sides: Vec<&str> = config
            .order
            .iter()
            .filter(|d| kept.iter().any(|k| k == &dlls[*d]))
            .map(|d| d.side.word())
            .collect();

        // FCS is given the raw list, both sides included, in order.
        let raw: Vec<&Path> = refs.iter().map(PathBuf::as_path).collect();
        let json =
            invoke_fcs_dump_project_with_refs(&paths, &raw, OracleRefScope::Exclusive, &[], None);
        let fcs = parse_fcs_uses_project(&json, &written);

        // Every cell must name the fixture: FCS binds one side's own type and
        // one side's `Both` member, so the DLLs loaded and the probes parse.
        let theirs_some = |probe: &str| {
            let idx = probes.iter().position(|p| p.name == probe).unwrap();
            let fu = fcs
                .iter()
                .find(|f| f.path.file_name() == written[idx].0.file_name())
                .unwrap();
            !fcs_record(fu, probes[idx].at).is_empty()
        };
        let fcs_side = match (theirs_some("OnlyLow"), theirs_some("OnlyHigh")) {
            (true, false) => Side::Low,
            (false, true) => Side::High,
            (low, high) => {
                failures.push(format!(
                    "  {} [PREMISE] FCS must bind exactly one side's own type \
                     (OnlyLow {low}, OnlyHigh {high})",
                    config.name
                ));
                continue;
            }
        };
        let from = match fcs_side {
            Side::Low => "FromLow",
            Side::High => "FromHigh",
        };
        if !theirs_some(from) {
            failures.push(format!(
                "  {} [PREMISE] FCS binds {} but not its Both.{from}",
                config.name,
                fcs_side.word()
            ));
        }
        let side_of = |p: &Path| config.order.iter().find(|d| dlls[*d] == p).map(|d| d.side);

        let order: Vec<String> = config.order.iter().map(Dll::dir).collect();
        let graded = grade(&env, &files, &probes, &fcs, &written, fcs_side, &side_of);
        let mut cells = Vec::new();
        for (probe, (verdict, theirs)) in probes.iter().zip(&graded) {
            let site = format!("{} {}", config.name, probe.name);
            let known = KNOWN_WRONG
                .iter()
                .find(|(s, _)| *s == site)
                .map(|(_, i)| *i);
            match (verdict, known) {
                (Verdict::Wrong(ours), None) => failures.push(format!(
                    "  {site} [WRONG]\n    FCS:  {theirs}\n    ours: {ours}"
                )),
                (Verdict::Wrong(_), Some(_)) => {}
                (_, Some(issue)) => failures.push(format!(
                    "  {site} [NOW RIGHT]: {issue} may be fixed; remove its pin"
                )),
                (_, None) => {}
            }
            if *verdict == Verdict::Agree {
                agreed.push(site.clone());
            }
            let ours = match verdict {
                Verdict::Decline => "decline".to_string(),
                Verdict::Agree => "agree".to_string(),
                Verdict::Wrong(o) => match known {
                    Some(issue) => format!("WRONG ({issue}) {o}"),
                    None => format!("WRONG {o}"),
                },
            };
            cells.push(format!("{}={theirs} ours {ours}", probe.name));
        }
        entries.push(format!(
            "{}\torder {} kept {} | {}",
            config.name,
            order.join(","),
            kept_sides.join(","),
            cells.join("; ")
        ));

        // The planted fault: the env as a mask keeping the lowest version
        // would build it (the lower of two same-token versions alone),
        // graded against the same FCS answer. It is caught only by a cell
        // the real env gets right, so the catch is the fault's own.
        let differ = config.order[0].version != config.order[1].version;
        let same_token = config.order[0].key == config.order[1].key;
        if differ && same_token && config.order[0].side == Side::High {
            let mut planted_refs = base_refs();
            planted_refs.extend(
                config
                    .order
                    .iter()
                    .filter(|d| d.side == Side::Low)
                    .map(|d| dlls[d].clone()),
            );
            let (planted, _) = build(&planted_refs);
            let planted_graded = grade(
                &planted, &files, &probes, &fcs, &written, fcs_side, &side_of,
            );
            if planted_graded
                .iter()
                .zip(&graded)
                .any(|((p, _), (real, _))| {
                    matches!(p, Verdict::Wrong(_)) && *real == Verdict::Agree
                })
            {
                planted_caught = true;
            }
        }
    }
    let missing_controls: Vec<&&str> = MUST_COMMIT
        .iter()
        .filter(|s| !agreed.iter().any(|a| a == **s))
        .collect();
    if !missing_controls.is_empty() {
        failures.push(format!(
            "  must-commit controls do not serve FCS's answer: {missing_controls:#?}"
        ));
    }
    if !planted_caught {
        failures.push(
            "  [PLANTED] a mask keeping the lowest version is not caught by any \
             higher-first, different-version, same-token cell the real env gets right"
                .to_string(),
        );
    }
    if std::env::var_os("BORZOI_GRID_REPORT").is_some() || !failures.is_empty() {
        for e in &entries {
            eprintln!("cell: {e}");
        }
    }
    assert!(
        failures.is_empty(),
        "{} same-name differential failure(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
    let manifest = Manifest::from_entries(entries).expect("manifest entries");
    check(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/manifests/same_name_unification_diff.txt"),
        &manifest,
        &format!(
            "{UPDATE_ENV}=1 cargo test -p borzoi --test all \
             same_name_unification_diff::same_named_references_agree_with_fcs_given_the_raw_list"
        ),
    );
}
