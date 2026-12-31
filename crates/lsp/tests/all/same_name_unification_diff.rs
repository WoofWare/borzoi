//! Two referenced DLLs with one simple name: what the F# compiler reads, and what
//! the env [`build_env_from_dll_paths`] builds answers.
//!
//! The compiler reads one DLL of each simple name and never sees what only the
//! other declares. Which one depends on the order of the list and on more, so the
//! env holds neither, and answers nothing. We, FCS and `fsc` are all given one
//! list, in one order. (Where the DLLs are a project's, the SDK's own rule may
//! settle the clash first: `reference_choice_msbuild_diff` has that.
//! `alias_resolve_through_diff` can't see a wrong choice, as it gives FCS only the
//! DLLs our env kept.)
//!
//! The grid ([`configs`]) is closed. It crosses which side is listed first with
//! different and equal versions, and with equal and different public key tokens,
//! and has a reference assembly beside an implementation. Each side is there alone
//! too.
//!
//! Each side declares a type of its own (`Shared.OnlyLow`, `Shared.OnlyHigh`)
//! and a type both declare (`Shared.Both`), whose static member (`FromLow`,
//! `FromHigh`) says which side's `Both` a name reached. "Low" and "high" name
//! the sides; under equal versions they share a version. Same-token sides are
//! unsigned; differing-token sides are public-signed with two framework keys.
//!
//! Five checks ride on every run:
//!
//! - **certain-implies-exact**: where we serve an answer, FCS records the same
//!   symbol, read from the side FCS bound (FCS names an assembly by its simple
//!   name, which both sides share, so a served entity's DLL is held to the
//!   side whose own type FCS resolves);
//! - **`fsc` agrees with FCS** about which probes compile, and neither reports
//!   anything but the names it can't find;
//! - **we answer where there is no clash**: every name FCS resolves in a side on
//!   its own, we serve, and beside another side we serve none;
//! - **a planted fault**: an env built as if the *highest* version were always
//!   kept must be caught;
//! - an exact **manifest** of both answers per cell, with the reference order
//!   and the DLLs the env kept
//!   (`tests/manifests/same_name_unification_diff.txt`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use borzoi::assembly_cache::{AssemblyCache, DoubtedDlls};
use borzoi::handlers::served_resolution_with_range;
use borzoi::observed::Unobserved;
use borzoi::semantic::{DllCache, build_env_from_dll_paths};
use borzoi_cst::syntax::{TextRange, TextSize};
use borzoi_oracle_harness::BoundedCommand;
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
            if self.reference_assembly { "-ref" } else { "" },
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

/// One reference set.
struct Config {
    name: String,
    /// The `Shared.dll`s, in the order both lists give them.
    order: Vec<Dll>,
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
                order: vec![low, high],
            });
            out.push(Config {
                name: format!("high-first {versions} {token_word}"),
                order: vec![high, low],
            });
        }
    }
    let low = Dll {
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
    for (name, order) in [
        ("low-first refasm-beside-impl", vec![low, high]),
        ("high-first refasm-beside-impl", vec![high, low]),
        ("low-alone", vec![low]),
        ("high-alone", vec![high]),
    ] {
        out.push(Config {
            name: name.to_string(),
            order,
        });
    }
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

/// The probes `fsc` finds a type error in, given `refs` in that order.
fn probes_fsc_rejects(probes: &[(PathBuf, String)], refs: &[PathBuf], out: &Path) -> Vec<PathBuf> {
    let root = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT unset; run under `nix develop`"),
    );
    let mut compilers: Vec<PathBuf> = crate::common::host_fs::read_dir(root.join("sdk"))
        .expect("DOTNET_ROOT has an sdk/ folder")
        .map(|sdk| sdk.unwrap().path().join("FSharp/fsc.dll"))
        .filter(|fsc| crate::common::host_fs::metadata(fsc).is_ok())
        .collect();
    compilers.sort();
    let mut cmd = Command::new("dotnet");
    cmd.arg(compilers.last().expect("an SDK with an F# compiler"))
        .args(["--nologo", "--target:library", "--noframework"])
        .args(["--targetprofile:netcore", "--simpleresolution"])
        .arg(format!("-o:{}", out.display()))
        .args(refs.iter().map(|r| format!("-r:{}", r.display())))
        .args(probes.iter().map(|(path, _)| path));
    let output = BoundedCommand::new(cmd)
        .run()
        .unwrap_or_else(|e| panic!("run fsc: {e}"));
    let messages = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // Anything but a name that it can't find would say nothing about which DLL it
    // read, and a probe with such an error isn't one that it accepts.
    let mut rejected = Vec::new();
    for error in messages.lines().filter(|line| line.contains("error")) {
        let at = probes.iter().map(|(path, _)| path).find(|path| {
            let file = path.file_name().unwrap().to_str().unwrap();
            error.contains(&format!("{file}(")) && error.contains("error FS0039")
        });
        let at = at.unwrap_or_else(|| panic!("an error that no probe is for:\n{messages}"));
        if !rejected.contains(at) {
            rejected.push(at.clone());
        }
    }
    assert!(
        !rejected.is_empty() && output.status.code() == Some(1),
        "fsc ends with {} and rejects {} probes:\n{messages}",
        output.status,
        rejected.len()
    );
    rejected
}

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

/// What everyone makes of one config.
struct Answers {
    rejected_by_fsc: Vec<PathBuf>,
    fcs: Vec<FileUses>,
    /// Our env and the DLLs it holds.
    ours: (AssemblyEnv, Vec<PathBuf>),
    /// The planted fault: an env without the low side.
    highest: AssemblyEnv,
}

/// Every probe under every reference set: we serve the compiler's answer where one
/// DLL has the name and none where two do, an env that always keeps the highest
/// version is caught, and both answers are pinned.
#[test]
fn same_named_references_agree_with_fcs_given_the_raw_list() {
    let root = TempDir::new().unwrap();
    let runtime = ensure_system_runtime_dll();
    let configs = configs();

    // Build every distinct DLL once.
    let mut dlls: BTreeMap<Dll, PathBuf> = BTreeMap::new();
    {
        let mut oracle = oracle().lock().unwrap();
        for dll in configs.iter().flat_map(|c| c.order.clone()) {
            if dlls.contains_key(&dll) {
                continue;
            }
            let out = root.path().join(dll.dir());
            let refs = std::slice::from_ref(&runtime);
            let built = match dll.key {
                None => oracle.compile(&dll.source(), "Shared", &out, refs),
                Some(key) => oracle.compile_signed(
                    &dll.source(),
                    "Shared",
                    &out,
                    refs,
                    &runtime.with_file_name(format!("{key}.dll")),
                ),
            }
            .unwrap_or_else(|e| panic!("{} does not compile: {e:#?}", dll.dir()));
            dlls.insert(dll, built);
        }
    }
    let refs_of = |config: &Config, sides: &[Side]| -> Vec<PathBuf> {
        let mut refs = base_refs();
        let shared = config.order.iter().filter(|d| sides.contains(&d.side));
        refs.extend(shared.map(|d| dlls[d].clone()));
        refs
    };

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
    let cache = AssemblyCache::at(root.path().join("cache"));
    // Our env gets the same list, without the framework's DLLs that no probe
    // and no rule needs: they'd take most of the time.
    let build = |refs: &[PathBuf]| {
        let needed = |dll: &&PathBuf| {
            let name = dll.file_stem().unwrap().to_str().unwrap();
            ["Shared", "FSharp.Core", "System.Runtime", "netstandard"].contains(&name)
        };
        let refs: Vec<PathBuf> = refs.iter().filter(needed).cloned().collect();
        let installed: std::collections::HashSet<PathBuf> = refs.iter().cloned().collect();
        build_env_from_dll_paths(
            refs.iter().map(PathBuf::as_path),
            DllCache::Used {
                cache: &cache,
                installed: &installed,
                doubted: &DoubtedDlls::default(),
            },
            &Unobserved::Harness.dated_observer(),
        )
    };

    // The two compilers and our env over every config, a few at a time. Each is
    // given the raw list, both sides included, in order.
    let raw_lists: Vec<Vec<PathBuf>> = configs
        .iter()
        .map(|config| refs_of(config, &[Side::Low, Side::High]))
        .collect();
    let high_alone = configs.iter().find(|c| c.name == "high-alone").unwrap();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let answers: BTreeMap<usize, Answers> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(refs) = raw_lists.get(i) else {
                            return mine;
                        };
                        let out = root.path().join(format!("fsc-{i}.dll"));
                        let rejected = probes_fsc_rejects(&written, refs, &out);
                        let raw: Vec<&Path> = refs.iter().map(PathBuf::as_path).collect();
                        let json = invoke_fcs_dump_project_with_refs(
                            &paths,
                            &raw,
                            OracleRefScope::Exclusive,
                            &[],
                            None,
                        );
                        let answers = Answers {
                            rejected_by_fsc: rejected,
                            fcs: parse_fcs_uses_project(&json, &written),
                            ours: build(refs),
                            highest: build(&refs_of(high_alone, &[Side::High])).0,
                        };
                        mine.push((i, answers));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().expect("a compiler worker"))
            .collect()
    });

    let mut failures = Vec::new();
    let mut entries = Vec::new();
    let mut planted_caught = false;
    for (i, config) in configs.iter().enumerate() {
        let Answers {
            rejected_by_fsc,
            fcs,
            ours: (env, kept),
            highest,
        } = &answers[&i];
        let kept_sides: Vec<&str> = config
            .order
            .iter()
            .filter(|d| kept.iter().any(|k| k == &dlls[*d]))
            .map(|d| d.side.word())
            .collect();

        for file in fcs {
            for error in &file.errors {
                if error.error_number != 39 {
                    failures.push(format!("  {} [PREMISE] FCS: {error:?}", config.name));
                }
            }
        }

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
        for (probe, (path, _)) in probes.iter().zip(&written) {
            let fsc_accepts = !rejected_by_fsc.contains(path);
            if fsc_accepts != theirs_some(probe.name) {
                failures.push(format!(
                    "  {} {} [PREMISE] fsc accepts it: {fsc_accepts}, and FCS says otherwise",
                    config.name, probe.name
                ));
            }
        }
        let side_of = |p: &Path| dlls.iter().find(|(_, dll)| *dll == p).map(|(d, _)| d.side);

        let order: Vec<String> = config.order.iter().map(Dll::dir).collect();
        let graded = grade(env, &files, &probes, fcs, &written, fcs_side, &side_of);
        let mut cells = Vec::new();
        for (probe, (verdict, theirs)) in probes.iter().zip(&graded) {
            let site = format!("{} {}", config.name, probe.name);
            let ours = match verdict {
                Verdict::Decline => "decline".to_string(),
                Verdict::Agree => "agree".to_string(),
                Verdict::Wrong(ours) => {
                    failures.push(format!(
                        "  {site} [WRONG]\n    FCS:  {theirs}\n    ours: {ours}"
                    ));
                    format!("WRONG {ours}")
                }
            };
            let alone = config.order.len() == 1;
            if (*verdict != Verdict::Decline) != (alone && theirs_some(probe.name)) {
                failures.push(format!("  {site} [ANSWER] FCS: {theirs}, ours {ours}"));
            }
            cells.push(format!("{}={theirs} ours {ours}", probe.name));
        }
        entries.push(format!(
            "{}\torder {} kept {} | {}",
            config.name,
            order.join(","),
            kept_sides.join(","),
            cells.join("; ")
        ));

        // The planted fault, graded against the same FCS answer.
        if fcs_side == Side::Low {
            let planted = grade(highest, &files, &probes, fcs, &written, fcs_side, &side_of);
            planted_caught |= planted.iter().any(|(v, _)| matches!(v, Verdict::Wrong(_)));
        }
    }
    if !planted_caught {
        failures.push(
            "  [PLANTED] an env that always keeps the highest version is not caught".to_string(),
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
