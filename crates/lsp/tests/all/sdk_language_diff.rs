//! [`SdkLanguageFacts`] against the compilers it describes: every SDK installed
//! under `$DOTNET_ROOT` has its own `FSharp/fsc.dll` run over every
//! `<LangVersion>` spelling, and what the compiler does with each is held
//! exactly to the reading its band's row gives (certain-implies-exact). An SDK
//! whose band has no row is reported, not graded: the table declines it, and
//! the LSP falls back to the pinned compiler's reading with no floor. A row no
//! installed SDK grades fails the run, because a row is a claim about a
//! compiler, and an ungraded one is a claim nothing has checked.
//!
//! What a compiler does with a spelling is read from the compiler's own
//! messages, never from its source:
//!
//! - FS0246 ("Unrecognized value") is [`LangVersionReading::Unrecognised`].
//! - FS3880 ("out of support") is [`LangVersionReading::OutOfSupport`], at the
//!   version the same spelling selects under `SKIP_VERSION_SUPPORTED_CHECK=1`,
//!   which lifts the refusal.
//! - Otherwise the compiler checks at some version, named by FS3350 ("Feature
//!   … is not available in F# *V*") on a probe file using a feature newer than
//!   *V*. Each probe is a parse-stage feature, so a parse-only run suffices.
//! - Where no probe fires, the version is at least the newest feature any
//!   probe gates in this compiler. A type-checked from-end slice (FS3303,
//!   preview-only in every compiler graded) then separates `preview` from the
//!   one listed (`--langversion:?`) numbered version at or above that feature;
//!   if more than one listed version could be it, the probes cannot tell them
//!   apart and the run fails, asking for a probe gated at the newer one.
//!
//! [`a_project_reads_langversion_with_its_sdks_compiler`] then checks the
//! plumbing: a project pinned to each installed SDK by `global.json` evaluates
//! to that SDK's compiler, and the workspace, the `.fsproj` diagnostics and the
//! fold read its `<LangVersion>` as that compiler does.
//! [`an_unknown_compiler_is_guessed_to_be_the_sdks_own`] checks the same for a
//! project that might replace its compiler, where the reading is only a guess.
//!
//! Requires the devshell's `$DOTNET_ROOT`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::sdk_language::{
    COMPILER_ENVIRONMENT, COMPILER_SELECTORS, FEATURE_SWITCH_CARRIERS, FEATURE_SWITCH_ITEMS,
    FEATURE_SWITCHES, LangVersionDoubt, LangVersionReading, LangVersionSelection, ProjectCompiler,
    RefusalKind, SdkLanguageFacts, UNLISTED_NEUTRAL_SWITCHES, VERSION_NEUTRAL_SWITCHES,
};
use borzoi::uri::UriExt as _;
use borzoi_cst::language_version::LanguageVersion;
use borzoi_msbuild::SdkVersion;
use borzoi_spawn::BoundedCommand;

use crate::common::host_fs::{self, HostPath as _};

/// One installed SDK's compiler.
struct Compiler {
    sdk: SdkVersion,
    fsc: PathBuf,
}

fn dotnet_root() -> PathBuf {
    std::env::var_os("DOTNET_ROOT")
        .map(PathBuf::from)
        .expect("DOTNET_ROOT unset (run under `nix develop`)")
}

/// Every SDK under `$DOTNET_ROOT/sdk` that ships an F# compiler, by version.
fn installed_compilers() -> Vec<Compiler> {
    let sdks = dotnet_root().join("sdk");
    let mut compilers: Vec<Compiler> = host_fs::read_dir(&sdks)
        .unwrap_or_else(|e| panic!("list {}: {e}", sdks.display()))
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let sdk = SdkVersion::parse(entry.file_name().to_str()?)?;
            let fsc = entry.path().join("FSharp").join("fsc.dll");
            fsc.host_is_file().then_some(Compiler { sdk, fsc })
        })
        .collect();
    compilers.sort_by(|a, b| a.sdk.cmp(&b.sdk));
    assert!(
        !compilers.is_empty(),
        "no SDK under {} ships FSharp/fsc.dll",
        sdks.display()
    );
    compilers
}

/// The reference assemblies a type-checked probe compiles against: one
/// `Microsoft.NETCore.App.Ref` pack's, chosen deterministically.
fn reference_assemblies() -> Vec<PathBuf> {
    let packs = dotnet_root()
        .join("packs")
        .join("Microsoft.NETCore.App.Ref");
    let mut dirs: Vec<PathBuf> = host_fs::read_dir(&packs)
        .unwrap_or_else(|e| panic!("list {}: {e}", packs.display()))
        .filter_map(|e| Some(e.ok()?.path().join("ref").join("net10.0")))
        .filter(|dir| dir.join("System.Runtime.dll").host_is_file())
        .collect();
    dirs.sort();
    let dir = dirs
        .pop()
        .unwrap_or_else(|| panic!("no ref/net10.0 pack under {}", packs.display()));
    let mut dlls: Vec<PathBuf> = host_fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("list {}: {e}", dir.display()))
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "dll"))
        .collect();
    dlls.sort();
    dlls
}

/// The probe sources, written once.
struct Probes {
    _dir: tempfile::TempDir,
    /// Parse-stage features, each gated at a known version in some compiler.
    parse: Vec<PathBuf>,
    /// A from-end slice, which the type checker refuses below `preview`
    /// (FS3303).
    preview: PathBuf,
    references: Vec<PathBuf>,
}

impl Probes {
    fn write() -> Probes {
        let dir = tempfile::tempdir().expect("temp dir");
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).expect("write probe");
            path
        };
        let parse = vec![
            // `AllowTypedLetUseAndBang`, F# 10.0.
            write(
                "TypedLetBang.fs",
                "module TypedLetBang\nlet f () = async {\n    let! x: int = async { return 1 }\n    return x\n}\n",
            ),
            // `PreprocessorElif`, F# 11.0.
            write(
                "Elif.fs",
                "module Elif\n#if A\nlet a = 1\n#elif B\nlet a = 2\n#endif\n",
            ),
        ];
        let preview = write(
            "FromEndSlice.fs",
            "module FromEndSlice\nlet a = [| 1; 2 |]\nlet b = a.[^1]\n",
        );
        Probes {
            _dir: dir,
            parse,
            preview,
            references: reference_assemblies(),
        }
    }
}

/// The `error FSnnnn: …` lines of a compiler run.
fn errors(output: &str) -> Vec<&str> {
    output
        .lines()
        .filter(|line| line.contains("error FS"))
        .collect()
}

fn has_error(output: &str, code: &str) -> bool {
    errors(output)
        .iter()
        .any(|line| line.contains(&format!("error {code}:")))
}

/// Run `compiler` with `args`, `SKIP_VERSION_SUPPORTED_CHECK` set to `1` when
/// `skip` and unset otherwise, and return its output.
fn run(compiler: &Compiler, args: &[OsString], skip: bool) -> String {
    run_with(compiler, args, skip.then_some("1"))
}

/// Run `compiler` with `args` and `SKIP_VERSION_SUPPORTED_CHECK` set to
/// `skip`, or unset for `None`, and return its output.
fn run_with(compiler: &Compiler, args: &[OsString], skip: Option<&str>) -> String {
    let mut cmd = Command::new("dotnet");
    cmd.arg("exec")
        .arg(&compiler.fsc)
        .arg("--nologo")
        .args(args);
    match skip {
        Some(value) => cmd.env("SKIP_VERSION_SUPPORTED_CHECK", value),
        None => cmd.env_remove("SKIP_VERSION_SUPPORTED_CHECK"),
    };
    // A refusal or a probe's error exits non-zero; the output is the answer.
    let output = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(300))
        .run()
        .unwrap_or_else(|e| panic!("fsc of SDK {}: {e}", compiler.sdk));
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

fn lang_arg(spelling: Option<&str>) -> Vec<OsString> {
    spelling
        .map(|s| vec![OsString::from(format!("--langversion:{s}"))])
        .unwrap_or_default()
}

/// A version the compiler names, as borzoi models it.
fn modelled(text: &str) -> Result<LanguageVersion, String> {
    LanguageVersion::from_lang_version_text(text)
        .filter(|v| *v != LanguageVersion::Preview)
        .ok_or_else(|| format!("the compiler names F# {text}, a version borzoi does not model"))
}

/// What the compiler says about versions, before any spelling is read.
struct Calibration {
    /// The numbered versions `--langversion:?` lists, ascending.
    listed: Vec<LanguageVersion>,
    /// The one it marks `(Default)`.
    marked_default: LanguageVersion,
    /// The newest version any parse probe's feature is introduced at, in this
    /// compiler: a version with no FS3350 on the probes is at least this.
    probed_top: LanguageVersion,
}

fn calibrate(compiler: &Compiler, probes: &Probes) -> Result<Calibration, String> {
    let help = run(compiler, &[OsString::from("--langversion:?")], false);
    let mut listed = Vec::new();
    let mut marked_default = None;
    for line in help.lines().map(str::trim) {
        let (text, is_default) = match line.strip_suffix("(Default)") {
            Some(text) => (text.trim(), true),
            None => (line, false),
        };
        if !text.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let version = modelled(text)?;
        listed.push(version);
        if is_default {
            marked_default = Some(version);
        }
    }
    listed.sort();
    let marked_default =
        marked_default.ok_or_else(|| format!("--langversion:? marks no default:\n{help}"))?;
    // The probes at the oldest listed version, the refusal lifted: every
    // probe this compiler gates fires, each naming its feature's version.
    let oldest = listed
        .first()
        .ok_or_else(|| format!("--langversion:? lists no version:\n{help}"))?;
    let mut args = lang_arg(Some(&oldest.to_string()));
    args.push("--parseonly".into());
    args.extend(probes.parse.iter().map(|p| p.as_os_str().to_owned()));
    let output = run(compiler, &args, true);
    let mut probed_top = None;
    for line in errors(&output) {
        if let Some((_, introduced)) = unavailable(line) {
            let introduced = modelled(introduced)?;
            probed_top = probed_top.max(Some(introduced));
        }
    }
    let probed_top =
        probed_top.ok_or_else(|| format!("no probe is gated in this compiler:\n{output}"))?;
    Ok(Calibration {
        listed,
        marked_default,
        probed_top,
    })
}

/// FS3350's `(current, introduced)` versions, if `line` is one.
fn unavailable(line: &str) -> Option<(&str, &str)> {
    let rest = line.split_once("error FS3350: ")?.1;
    let rest = rest.split_once("is not available in F# ")?.1;
    let (current, rest) = rest.split_once(". Please use language version ")?;
    let introduced = rest.split_once(" or greater")?.0;
    Some((current, introduced))
}

/// What `compiler` does with `--langversion:<spelling>` (no flag for `None`).
fn measure(
    compiler: &Compiler,
    probes: &Probes,
    calibration: &Calibration,
    spelling: Option<&str>,
    skip: bool,
) -> Result<LangVersionReading, String> {
    let mut args = lang_arg(spelling);
    args.push("--parseonly".into());
    args.extend(probes.parse.iter().map(|p| p.as_os_str().to_owned()));
    let output = run(compiler, &args, skip);
    if has_error(&output, "FS0246") {
        return Ok(LangVersionReading::Unrecognised);
    }
    if has_error(&output, "FS3880") {
        if skip {
            return Err(format!("FS3880 with the check skipped:\n{output}"));
        }
        return match measure(compiler, probes, calibration, spelling, true)? {
            LangVersionReading::Checks(version) => Ok(LangVersionReading::OutOfSupport(version)),
            other => Err(format!("FS3880, then {other:?} with the check skipped")),
        };
    }
    let mut current = None;
    for line in errors(&output) {
        let Some((named, _)) = unavailable(line) else {
            return Err(format!("an error no probe accounts for:\n{output}"));
        };
        let named = modelled(named)?;
        if current.is_some_and(|c| c != named) {
            return Err(format!("FS3350 names two versions:\n{output}"));
        }
        current = Some(named);
    }
    if let Some(version) = current {
        return Ok(LangVersionReading::Checks(version));
    }
    let mut args = lang_arg(spelling);
    args.extend(["--typecheckonly".into(), "--noframework".into()]);
    let core = compiler.fsc.with_file_name("FSharp.Core.dll");
    for reference in std::iter::once(&core).chain(&probes.references) {
        let mut arg = OsString::from("-r:");
        arg.push(reference);
        args.push(arg);
    }
    args.push(probes.preview.as_os_str().to_owned());
    let checked = run(compiler, &args, skip);
    let errors = errors(&checked);
    if errors.is_empty() {
        return Ok(LangVersionReading::Checks(LanguageVersion::Preview));
    }
    if !errors.iter().all(|line| line.contains("error FS3303:")) {
        return Err(format!("the preview probe fails otherwise:\n{checked}"));
    }
    let candidates: Vec<_> = calibration
        .listed
        .iter()
        .filter(|v| **v >= calibration.probed_top)
        .collect();
    match candidates.as_slice() {
        [only] => Ok(LangVersionReading::Checks(**only)),
        _ => Err(format!(
            "the probes cannot tell {candidates:?} apart; add a parse probe for a feature \
             introduced at the newer of them"
        )),
    }
}

/// Every spelling graded: the absent value, each alias in two cases, each
/// numbered version in both forms the pinned compiler takes, and spellings
/// no graded compiler recognises.
fn spellings() -> Vec<Option<String>> {
    let mut out: Vec<Option<String>> = vec![None];
    for alias in ["default", "latest", "latestmajor", "preview"] {
        out.push(Some(alias.to_string()));
        out.push(Some(alias.to_ascii_uppercase()));
    }
    for version in LanguageVersion::NUMBERED {
        let text = version.to_string();
        if let Some(short) = text.strip_suffix(".0") {
            out.push(Some(short.to_string()));
        }
        out.push(Some(text));
    }
    for junk in ["4", "4.8", "5.00", "11.2", "12", "12.0", "bogus"] {
        out.push(Some(junk.to_string()));
    }
    out
}

/// Every spelling's measured reading, measured on a few threads at a time.
fn measure_all(
    compiler: &Compiler,
    probes: &Probes,
    calibration: &Calibration,
) -> BTreeMap<Option<String>, Result<LangVersionReading, String>> {
    let spellings = spellings();
    let chunk = spellings.len().div_ceil(6);
    std::thread::scope(|scope| {
        let handles: Vec<_> = spellings
            .chunks(chunk)
            .map(|batch| {
                scope.spawn(move || {
                    batch
                        .iter()
                        .map(|s| {
                            let reading =
                                measure(compiler, probes, calibration, s.as_deref(), false);
                            (s.clone(), reading)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("a measuring thread panicked"))
            .collect()
    })
}

fn spelling_name(spelling: &Option<String>) -> &str {
    spelling.as_deref().unwrap_or("(unset)")
}

#[test]
fn every_installed_compiler_reads_langversion_as_its_row_says() {
    let probes = Probes::write();
    let compilers = installed_compilers();
    let mut failures = Vec::new();
    for compiler in &compilers {
        let row = SdkLanguageFacts::for_sdk(&compiler.sdk);
        let calibration = match calibrate(compiler, &probes) {
            Ok(calibration) => calibration,
            Err(why) if row.is_some() => {
                failures.push(format!("SDK {}: cannot calibrate: {why}", compiler.sdk));
                continue;
            }
            Err(why) => {
                eprintln!(
                    "SDK {} (no row, declined): cannot calibrate: {why}",
                    compiler.sdk
                );
                continue;
            }
        };
        let measured = measure_all(compiler, &probes, &calibration);
        let Some(facts) = row else {
            eprintln!(
                "SDK {} has no row; the table declines it. Measured:",
                compiler.sdk
            );
            for (spelling, reading) in &measured {
                eprintln!("  {:>12}  {reading:?}", spelling_name(spelling));
            }
            continue;
        };
        eprintln!("SDK {}: grading {facts:?}", compiler.sdk);
        if facts.default != calibration.marked_default {
            failures.push(format!(
                "SDK {}: --langversion:? marks {} the default, the row says {}",
                compiler.sdk, calibration.marked_default, facts.default
            ));
        }
        let newest = calibration.listed.last().copied();
        if newest != Some(facts.newest) {
            failures.push(format!(
                "SDK {}: --langversion:? lists up to {newest:?}, the row says {}",
                compiler.sdk, facts.newest
            ));
        }
        for (spelling, reading) in &measured {
            let ours = facts.reading(spelling.as_deref());
            match reading {
                Ok(theirs) if *theirs == ours => {}
                Ok(theirs) => failures.push(format!(
                    "SDK {}: {}: the compiler {theirs:?}, the row {ours:?}",
                    compiler.sdk,
                    spelling_name(spelling)
                )),
                Err(why) => failures.push(format!(
                    "SDK {}: {}: unmeasurable: {why}",
                    compiler.sdk,
                    spelling_name(spelling)
                )),
            }
        }
        // `1` lifts the floor (graded above); `project_compiler` claims no
        // other value does.
        if let Some(below) = LanguageVersion::NUMBERED
            .iter()
            .rev()
            .find(|v| **v < facts.floor)
        {
            let mut args = lang_arg(Some(&below.to_string()));
            args.push("--parseonly".into());
            args.extend(probes.parse.iter().map(|p| p.as_os_str().to_owned()));
            for value in ["true", "0", " 1"] {
                let output = run_with(compiler, &args, Some(value));
                if !has_error(&output, "FS3880") {
                    failures.push(format!(
                        "SDK {}: F# {below} with SKIP_VERSION_SUPPORTED_CHECK={value:?} is not \
                         refused, but only `1` lifts the floor in borzoi's model:\n{output}",
                        compiler.sdk
                    ));
                }
            }
        }
    }
    for (major, minor, band) in SdkLanguageFacts::graded_bands() {
        let graded = compilers.iter().any(|c| {
            !c.sdk.is_prerelease()
                && (c.sdk.major(), c.sdk.minor(), c.sdk.feature_band()) == (major, minor, band)
        });
        if !graded {
            failures.push(format!(
                "the row for {major}.{minor}.{band}xx is graded by no installed SDK: drop it, or \
                 install an SDK of that band for this differential"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A minimal SDK project pinned by `global.json` to exactly `sdk`, with
/// `lang` as its `<LangVersion>` and one Compile item, `A.fs`, holding
/// `source`.
fn pinned_project(dir: &Path, sdk: &SdkVersion, lang: Option<&str>, source: &str) -> PathBuf {
    std::fs::write(
        dir.join("global.json"),
        format!(r#"{{ "sdk": {{ "version": "{sdk}", "rollForward": "disable" }} }}"#),
    )
    .unwrap();
    let lang = lang
        .map(|l| format!("<LangVersion>{l}</LangVersion>"))
        .unwrap_or_default();
    let fsproj = dir.join("App.fsproj");
    std::fs::write(
        &fsproj,
        format!(
            r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><TargetFramework>net10.0</TargetFramework>{lang}</PropertyGroup>
  <ItemGroup><Compile Include="A.fs" /></ItemGroup>
</Project>
"#
        ),
    )
    .unwrap();
    std::fs::write(dir.join("A.fs"), source).unwrap();
    fsproj
}

/// A file whose tree differs either side of the F# 8 strict-indentation
/// boundary.
const STRADDLING: &str = "match x with\n";

/// The environments a project is evaluated under, each with whether it skips
/// the compiler's support check: the test's own, one with `DOTNET_HOST_PATH`
/// set, as `dotnet build` sets it (the evaluation cannot decide the SDK's gate
/// on it either way, and the compiler is the SDK's under both arms), and one
/// with `SKIP_VERSION_SUPPORTED_CHECK=1`, which lifts the floor. Each names
/// the `borzoi` binary as its hostfxr helper
/// ([`crate::common::hostfxr::checked`]), so the workspaces built over them
/// and the `.fsproj` diagnostics rendered under them name the same one.
fn environments() -> Vec<(&'static str, SdkDiscoveryEnv, bool)> {
    let mut plain = crate::common::hostfxr::checked(SdkDiscoveryEnv::from_process_env());
    plain
        .build_environment
        .retain(|name, _| name != "SKIP_VERSION_SUPPORTED_CHECK");
    let mut hosted = plain.clone();
    hosted.build_environment.insert(
        "DOTNET_HOST_PATH".to_string(),
        dotnet_root().join("dotnet").display().to_string(),
    );
    let mut skipped = plain.clone();
    skipped
        .build_environment
        .insert("SKIP_VERSION_SUPPORTED_CHECK".to_string(), "1".to_string());
    vec![
        ("plain", plain, false),
        ("DOTNET_HOST_PATH", hosted, false),
        ("support check skipped", skipped, true),
    ]
}

#[test]
fn a_project_reads_langversion_with_its_sdks_compiler() {
    let mut graded = 0;
    for compiler in installed_compilers() {
        if compiler.sdk.is_prerelease() {
            continue;
        }
        for (lang, (route, env, skipped)) in [None, Some("7.0"), Some("11")]
            .into_iter()
            .flat_map(|lang| environments().into_iter().map(move |env| (lang, env)))
        {
            let dir = tempfile::tempdir().unwrap();
            let fsproj = pinned_project(dir.path(), &compiler.sdk, lang, STRADDLING);
            let mut workspace = crate::common::workspace(env.clone());
            let facts = SdkLanguageFacts::for_sdk(&compiler.sdk);
            assert_eq!(
                workspace.compiler_sdk_for_project(&fsproj).as_ref(),
                facts.map(|_| &compiler.sdk),
                "a project pinned to SDK {} builds with its compiler ({route}), named for a \
                 graded SDK",
                compiler.sdk
            );
            let selection = workspace.lang_version_selection(&fsproj);
            let Some(facts) = facts else {
                assert_eq!(selection.refusal, None, "no floor for an SDK with no row");
                continue;
            };
            graded += 1;
            let expected = match facts.reading(lang) {
                LangVersionReading::Checks(v) => (v, None),
                LangVersionReading::OutOfSupport(v) if skipped => (v, None),
                LangVersionReading::OutOfSupport(v) => {
                    (v, Some(RefusalKind::OutOfSupport { floor: facts.floor }))
                }
                LangVersionReading::Unrecognised => (
                    lang.and_then(LanguageVersion::from_lang_version_text)
                        .unwrap_or(facts.default),
                    Some(RefusalKind::Unrecognised),
                ),
            };
            assert_eq!(
                (
                    selection.version,
                    selection.refusal.as_ref().map(|r| r.kind)
                ),
                expected,
                "SDK {}, LangVersion {lang:?} ({route})",
                compiler.sdk
            );
            let project_compiler = ProjectCompiler {
                sdk: compiler.sdk.clone(),
                support_check_skipped: skipped,
            };
            assert_eq!(
                selection,
                LangVersionSelection::of(
                    workspace.project(&fsproj).unwrap(),
                    Some(&project_compiler)
                )
            );

            // The `.fsproj` diagnostics report the refusal, and only it.
            let text = host_fs::read_to_string(&fsproj).unwrap();
            let diags = borzoi::fsproj_diagnostics::diagnostics_for(
                &text,
                &fsproj,
                &env,
                &workspace.build_properties(),
            );
            let reported: Vec<_> = diags
                .iter()
                .filter_map(|d| match &d.code {
                    Some(lsp_types::NumberOrString::String(code)) => Some(code.as_str()),
                    _ => None,
                })
                .collect();
            let expected_code = selection.refusal.as_ref().map(|r| r.code());
            assert_eq!(
                reported,
                expected_code.into_iter().collect::<Vec<_>>(),
                "SDK {}, LangVersion {lang:?}: {diags:#?}",
                compiler.sdk
            );

            // A refused version is a guess, so the straddling file refuses
            // the fold; a version the compiler checks at folds it.
            let mut sema = borzoi::semantic::SemanticState::new();
            let docs = borzoi::vfs::Vfs::new();
            let folds = sema
                .parses_for_project(&fsproj, &mut workspace, &docs)
                .is_some();
            assert_eq!(
                folds,
                selection.refusal.is_none(),
                "SDK {}, LangVersion {lang:?}: a refusal doubts the version",
                compiler.sdk
            );
        }
    }
    assert!(
        graded > 0,
        "no installed SDK has a row to check the plumbing with"
    );
}

/// The messages of the FS3350 errors the server reports for the file at `path`,
/// under `env`.
fn served_unavailable_features(path: &Path, env: &SdkDiscoveryEnv) -> Vec<String> {
    let mut state = crate::common::state();
    state.workspace = crate::common::workspace(env.clone());
    let params = lsp_types::DocumentDiagnosticParams {
        text_document: lsp_types::TextDocumentIdentifier {
            uri: lsp_types::Uri::from_file_path(path).unwrap(),
        },
        identifier: None,
        previous_result_id: None,
        work_done_progress_params: Default::default(),
        partial_result_params: Default::default(),
    };
    let (result, _) = borzoi::handlers::diagnostic::handle(&mut state, params);
    let lsp_types::DocumentDiagnosticReportResult::Report(
        lsp_types::DocumentDiagnosticReport::Full(report),
    ) = result
    else {
        panic!("a first pull is answered in full: {result:?}");
    };
    report
        .full_document_diagnostic_report
        .items
        .into_iter()
        .map(|d| d.message)
        .filter(|message| message.contains("is not available in F#"))
        .collect()
}

/// A project with a target of its own might run any compiler, so the server
/// names none. It still reads `<LangVersion>` as the compiler of the project's
/// SDK does: the error it reports for `#elif` is the one that compiler reports.
/// What only a known compiler can establish is withheld: a refusal (FS3880,
/// FS0246), and any floor above the oldest version.
///
/// A compiler that has no `#elif` feature (SDK 10.0.1xx's) builds this file at
/// its default version, so there the project is read as the pinned compiler
/// reads it, which reports nothing at that version either.
#[test]
fn an_unknown_compiler_is_guessed_to_be_the_sdks_own() {
    const ELIF: &str = "module A\n#if ONE\nlet a = 1\n#elif TWO\nlet a = 2\n#endif\n";
    let (_, env, _) = environments().remove(0);
    let mut reported_by_default = 0;
    let mut refused = 0;
    let mut without_elif = 0;
    for compiler in graded_compilers() {
        for lang in [
            None,
            Some("default"),
            Some("latest"),
            Some("latestmajor"),
            Some("7.0"),
            Some("10.0"),
            Some("11.0"),
            Some("preview"),
            Some("12.0"),
        ] {
            let at = format!("SDK {}, LangVersion {lang:?}", compiler.sdk);
            let dir = tempfile::tempdir().unwrap();
            let fsproj = pinned_project(dir.path(), &compiler.sdk, lang, ELIF);
            let text = host_fs::read_to_string(&fsproj)
                .unwrap()
                .replace("</Project>", r#"<Target Name="Mine" /></Project>"#);
            std::fs::write(&fsproj, &text).unwrap();
            let file = dir.path().join("A.fs");

            let mut workspace = crate::common::workspace(env.clone());
            assert_eq!(workspace.compiler_sdk_for_project(&fsproj), None, "{at}");
            assert_eq!(
                workspace.compiler_floor_for_project(&fsproj),
                LanguageVersion::MIN,
                "{at}"
            );
            let selection = workspace.lang_version_selection(&fsproj);
            assert_eq!(selection.refusal, None, "{at}");
            let project_diagnostics = borzoi::fsproj_diagnostics::diagnostics_for(
                &text,
                &fsproj,
                &env,
                &workspace.build_properties(),
            );
            assert!(
                project_diagnostics.iter().all(|d| d.code.is_none()),
                "{at}: {project_diagnostics:#?}"
            );

            let compile = |lang| {
                let mut args = lang_arg(lang);
                args.push("--parseonly".into());
                args.push(file.as_os_str().to_owned());
                run(&compiler, &args, false)
            };
            if !has_error(&compile(Some("10.0")), "FS3350") {
                without_elif += 1;
                assert_eq!(
                    selection.version,
                    lang.and_then(LanguageVersion::from_lang_version_text)
                        .unwrap_or(LanguageVersion::DEFAULT),
                    "{at}"
                );
                if lang.is_none() {
                    let output = compile(lang);
                    assert_eq!(errors(&output), Vec::<&str>::new(), "{at}");
                    let ours = served_unavailable_features(&file, &env);
                    assert_eq!(ours, Vec::<String>::new(), "{at}");
                }
                continue;
            }

            let output = compile(lang);
            if has_error(&output, "FS3880") || has_error(&output, "FS0246") {
                refused += 1;
                continue;
            }
            let theirs: Vec<&str> = errors(&output)
                .into_iter()
                .filter_map(|line| Some(line.split_once("error FS3350: ")?.1.trim()))
                .collect();
            let ours = served_unavailable_features(&file, &env);
            assert_eq!(ours, theirs, "{at}:\n{output}");
            if lang.is_none() && !ours.is_empty() {
                reported_by_default += 1;
            }
        }
    }
    assert!(
        reported_by_default > 0,
        "no installed graded SDK defaults to a version without `#elif`"
    );
    assert!(refused > 0, "no `<LangVersion>` here is refused");
    assert!(
        without_elif > 0,
        "every installed graded SDK's compiler has `#elif`: drop the case for one that lacks it"
    );
}

/// The installed SDKs with a graded row, newest first.
fn graded_compilers() -> Vec<Compiler> {
    let mut graded: Vec<Compiler> = installed_compilers()
        .into_iter()
        .filter(|c| SdkLanguageFacts::for_sdk(&c.sdk).is_some())
        .collect();
    graded.reverse();
    assert!(!graded.is_empty(), "no installed SDK has a row");
    graded
}

/// What MSBuild evaluates each of `names` to in `fsproj`, run through the
/// `dotnet` host as `dotnet build` runs it (so with `DOTNET_HOST_PATH` set).
fn msbuild_properties(fsproj: &Path, names: &[&str]) -> BTreeMap<String, String> {
    let mut cmd = Command::new("dotnet");
    cmd.current_dir(fsproj.parent().unwrap())
        .arg("msbuild")
        .arg(fsproj)
        .args(["-nologo", "-nodeReuse:false"])
        .args(names.iter().map(|n| format!("-getProperty:{n}")))
        .env_remove("SKIP_VERSION_SUPPORTED_CHECK");
    let output = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(300))
        .run()
        .unwrap_or_else(|e| panic!("dotnet msbuild {}: {e}", fsproj.display()));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "dotnet msbuild -getProperty output is not JSON ({e}):\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    names
        .iter()
        .map(|name| {
            let value = json["Properties"][name]
                .as_str()
                .unwrap_or_else(|| panic!("no {name} in {json}"));
            (name.to_string(), value.to_string())
        })
        .collect()
}

/// The compiler a build of an ordinary project on each graded SDK runs is that
/// SDK's `fsc.dll`, under either arm of the SDK's `DOTNET_HOST_PATH` gate, and
/// the server names it under both.
///
/// MSBuild, run through the host as `dotnet build` is, takes the set arm:
/// `$(DotnetFscCompilerPath)` names the SDK's `fsc.dll`, and no F# shim
/// overrides it. Under the unset arm the `Fsc` task runs the tool beside its
/// own assembly, `$(FSharpBuildAssemblyFile)`, which is the SDK's, beside the
/// same `fsc.dll`.
#[test]
fn the_build_runs_the_compiler_the_server_names() {
    for compiler in graded_compilers() {
        let dir = tempfile::tempdir().unwrap();
        let fsproj = pinned_project(dir.path(), &compiler.sdk, None, STRADDLING);
        let props = msbuild_properties(
            &fsproj,
            &[
                "DotnetFscCompilerPath",
                "FSharpBuildAssemblyFile",
                "FSharp_Shim_Present",
            ],
        );
        let sdk_file = |name: &str, file: &str| {
            borzoi::sdk_language::sdk_version_of_sdk_file(&props[name], &["FSharp", file])
        };
        assert_eq!(
            sdk_file("DotnetFscCompilerPath", "fsc.dll").as_ref(),
            Some(&compiler.sdk),
            "{props:?}"
        );
        assert_eq!(
            sdk_file("FSharpBuildAssemblyFile", "FSharp.Build.dll").as_ref(),
            Some(&compiler.sdk),
            "{props:?}"
        );
        assert!(
            compiler
                .fsc
                .with_file_name("FSharp.Build.dll")
                .host_is_file(),
            "the task assembly sits beside {}",
            compiler.fsc.display()
        );
        assert_eq!(props["FSharp_Shim_Present"], "", "{props:?}");
        // The install's workload manifests are held apart from foreign build
        // code, or no project on a real install would have its compiler named.
        let (_, plain, _) = environments().remove(0);
        let mut workspace = crate::common::workspace(plain);
        let parsed = workspace.project(&fsproj).unwrap();
        assert!(
            !parsed.workload_definitions.targets.is_empty(),
            "the install's workload manifests define targets"
        );
        assert!(!parsed.foreign_definitions.defines_build_code());
        for (route, env, _) in environments() {
            let mut workspace = crate::common::workspace(env);
            assert_eq!(
                workspace.compiler_sdk_for_project(&fsproj).as_ref(),
                Some(&compiler.sdk),
                "{route}"
            );
        }
    }
}

/// Where a test project defines something: the project body, an imported
/// file, under a condition the evaluation cannot decide, in a target body,
/// and as a task output.
#[derive(Debug, Clone, Copy)]
enum Site {
    Body,
    DirectoryBuildProps,
    Undecidable,
    TargetBody,
    TaskOutput,
}

const SITES: [Site; 5] = [
    Site::Body,
    Site::DirectoryBuildProps,
    Site::Undecidable,
    Site::TargetBody,
    Site::TaskOutput,
];

/// A project on `sdk` whose `site` defines `property` as `value`, plus
/// `targets` in its `Directory.Build.targets`.
fn project_defining(
    dir: &Path,
    sdk: &SdkVersion,
    site: Site,
    property: &str,
    targets: &str,
) -> PathBuf {
    let fsproj = pinned_project(dir, sdk, None, STRADDLING);
    let write = format!("<{property}>/opt/elsewhere</{property}>");
    let (body, props) = match site {
        Site::Body => (
            format!("<PropertyGroup>{write}</PropertyGroup>"),
            String::new(),
        ),
        Site::DirectoryBuildProps => (
            String::new(),
            format!("<PropertyGroup>{write}</PropertyGroup>"),
        ),
        Site::Undecidable => (
            format!(r#"<PropertyGroup Condition="'É' == 'Ê'">{write}</PropertyGroup>"#),
            String::new(),
        ),
        Site::TargetBody => (
            format!(
                r#"<Target Name="Pick" BeforeTargets="CoreCompile"><PropertyGroup>{write}</PropertyGroup></Target>"#
            ),
            String::new(),
        ),
        Site::TaskOutput => (
            format!(
                r#"<Target Name="Pick" BeforeTargets="CoreCompile"><CreateProperty Value="/opt/elsewhere"><Output TaskParameter="Value" PropertyName="{property}" /></CreateProperty></Target>"#
            ),
            String::new(),
        ),
    };
    let text = host_fs::read_to_string(&fsproj).unwrap();
    std::fs::write(
        &fsproj,
        text.replace("</Project>", &format!("{body}\n</Project>")),
    )
    .unwrap();
    std::fs::write(
        dir.join("Directory.Build.props"),
        format!("<Project>{props}</Project>"),
    )
    .unwrap();
    std::fs::write(
        dir.join("Directory.Build.targets"),
        format!("<Project>{targets}</Project>"),
    )
    .unwrap();
    fsproj
}

/// Anything outside the SDK that could choose the compiler makes the server
/// decline to name it: every selector, at every site in turn (each site meets
/// every fourth or fifth selector, and `DotnetFscCompilerPath` meets all of
/// them), any build code (a target or task, whatever it does), a reshaped
/// target graph, and a selector in the environment or as a global. An
/// evaluation-time write of anything else leaves the SDK's compiler named.
#[test]
fn a_compiler_choice_from_outside_the_sdk_declines() {
    let compiler = graded_compilers().remove(0);
    let (_, plain, _) = environments().remove(0);
    let named = |fsproj: &Path, env: &SdkDiscoveryEnv| {
        crate::common::workspace(env.clone()).compiler_sdk_for_project(fsproj)
    };
    let mut cases: Vec<(Site, &str)> = COMPILER_SELECTORS
        .iter()
        .enumerate()
        .map(|(i, selector)| (SITES[i % SITES.len()], *selector))
        .collect();
    cases.extend(SITES.iter().map(|site| (*site, "DotnetFscCompilerPath")));
    for (site, selector) in cases {
        let dir = tempfile::tempdir().unwrap();
        let fsproj = project_defining(dir.path(), &compiler.sdk, site, selector, "");
        assert_eq!(named(&fsproj, &plain), None, "{selector} at {site:?}");
    }
    for site in SITES {
        let dir = tempfile::tempdir().unwrap();
        let fsproj = project_defining(dir.path(), &compiler.sdk, site, "LangVersionNote", "");
        // A target body or a task output is build code, which may do anything.
        let build_code = matches!(site, Site::TargetBody | Site::TaskOutput);
        assert_eq!(
            named(&fsproj, &plain).as_ref(),
            (!build_code).then_some(&compiler.sdk),
            "a non-selector at {site:?}"
        );
    }
    for targets in [
        r#"<Target Name="CoreCompile" />"#,
        r#"<UsingTask TaskName="Fsc" AssemblyFile="/opt/My.Build.dll" />"#,
        r#"<UsingTask TaskName="Review.Fsc" AssemblyFile="/opt/My.Build.dll" Override="true" />"#,
        r#"<Target Name="Build"><Exec Command="dotnet /opt/fsc.dll" /></Target>"#,
        r#"<Target Name="Note" AfterTargets="Build"><Message Text="built" /></Target>"#,
        r#"<PropertyGroup><BuildDependsOn>Mine</BuildDependsOn></PropertyGroup>"#,
        r#"<Import Project="$(MSBuildToolsPath)/Microsoft.CSharp.targets" />"#,
        r#"<PropertyGroup><Selector>DotnetFscCompilerPath</Selector></PropertyGroup><Target Name="Pick" BeforeTargets="CoreCompile"><CreateProperty Value="x"><Output TaskParameter="Value" PropertyName="$(Selector)" /></CreateProperty></Target>"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let fsproj = project_defining(
            dir.path(),
            &compiler.sdk,
            Site::Body,
            "LangVersionNote",
            targets,
        );
        assert_eq!(named(&fsproj, &plain), None, "{targets}");
    }
    let dir = tempfile::tempdir().unwrap();
    let fsproj = pinned_project(dir.path(), &compiler.sdk, None, STRADDLING);
    for selector in COMPILER_SELECTORS
        .iter()
        .filter(|s| !s.eq_ignore_ascii_case("DOTNET_HOST_PATH"))
    {
        let mut env = plain.clone();
        env.build_environment
            .insert(selector.to_string(), "/opt/elsewhere".to_string());
        assert_eq!(named(&fsproj, &env), None, "{selector} in the environment");
        let globals = HashMap::from([(selector.to_string(), "/opt/elsewhere".to_string())]);
        let mut workspace = crate::common::workspace_with_build_properties(plain.clone(), globals);
        assert_eq!(
            workspace.compiler_sdk_for_project(&fsproj),
            None,
            "{selector} as a global"
        );
    }
    for variable in COMPILER_ENVIRONMENT {
        let mut env = plain.clone();
        env.build_environment
            .insert(variable.to_string(), "/opt/elsewhere".to_string());
        assert_eq!(named(&fsproj, &env), None, "{variable} in the environment");
    }
    let dir = tempfile::tempdir().unwrap();
    let redirected = pinned_project(dir.path(), &compiler.sdk, None, STRADDLING);
    let text = host_fs::read_to_string(&redirected).unwrap().replace(
        r#"<Project Sdk="Microsoft.NET.Sdk">"#,
        r#"<Project Sdk="Microsoft.NET.Sdk" DefaultTargets="Clean">"#,
    );
    assert!(text.contains("DefaultTargets"));
    std::fs::write(&redirected, text).unwrap();
    assert_eq!(
        named(&redirected, &plain),
        None,
        "a redirected default target"
    );
    let globals = HashMap::from([("BuildDependsOn".to_string(), "Clean".to_string())]);
    let mut workspace = crate::common::workspace_with_build_properties(plain.clone(), globals);
    assert_eq!(
        workspace.compiler_sdk_for_project(&fsproj),
        None,
        "a target graph reshaped by a global"
    );
}

/// A target outside the SDK that may write `$(LangVersion)` before
/// `CoreCompile` reads it leaves the value the compiler is handed
/// unestablished: no refusal is reported. The files still parse at the
/// evaluated version (the boundary in `sdk_language`'s module docs).
#[test]
fn a_build_time_langversion_write_reports_no_refusal() {
    let compiler = graded_compilers()
        .into_iter()
        .find(|c| SdkLanguageFacts::for_sdk(&c.sdk).unwrap().floor > LanguageVersion::V7_0)
        .expect("an installed graded SDK with a floor above F# 7.0");
    let dir = tempfile::tempdir().unwrap();
    let fsproj = pinned_project(dir.path(), &compiler.sdk, Some("7.0"), STRADDLING);
    let text = host_fs::read_to_string(&fsproj).unwrap().replace(
        "</Project>",
        r#"<Target Name="Raise" BeforeTargets="CoreCompile"><PropertyGroup><LangVersion>8.0</LangVersion></PropertyGroup></Target></Project>"#,
    );
    std::fs::write(&fsproj, &text).unwrap();
    let (_, env, _) = environments().remove(0);
    let mut workspace = crate::common::workspace(env.clone());
    let parsed = workspace.project(&fsproj).unwrap();
    assert!(!parsed.property("LangVersion").untrusted_cause().is_some());
    assert!(borzoi::sdk_language::lang_version_untrusted_cause(parsed).is_some());
    let diags = borzoi::fsproj_diagnostics::diagnostics_for(
        &text,
        &fsproj,
        &env,
        &workspace.build_properties(),
    );
    assert!(
        diags
            .iter()
            .all(|d| d.code != Some(lsp_types::NumberOrString::String("FS3880".to_string()))),
        "{diags:#?}"
    );
    let mut sema = borzoi::semantic::SemanticState::new();
    let docs = borzoi::vfs::Vfs::new();
    assert!(
        sema.parses_for_project(&fsproj, &mut workspace, &docs)
            .is_some(),
        "the files parse at the evaluated version: a build-time rewrite is unmodelled for the \
         parse, and only withholds the refusal"
    );
}

/// The SDK's files that choose its F# compiler: its F# props and targets, and
/// the .NET SDK's F# shims that import them.
fn compiler_choice_files(sdk_dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let fsharp = sdk_dir.join("FSharp");
    let shims = sdk_dir
        .join("Sdks")
        .join("Microsoft.NET.Sdk")
        .join("targets");
    for (dir, keep) in [
        (&fsharp, (|_: &str| true) as fn(&str) -> bool),
        (&shims, |name: &str| {
            name.starts_with("Microsoft.NET.Sdk.FSharp")
        }),
    ] {
        for entry in
            host_fs::read_dir(dir).unwrap_or_else(|e| panic!("list {}: {e}", dir.display()))
        {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let lower = name.to_ascii_lowercase();
            if keep(&name) && (lower.ends_with(".props") || lower.ends_with(".targets")) {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// Every property the SDK's own files read in choosing the compiler a build
/// runs: the `Fsc` task's `ToolPath`, `ToolExe` and `DotnetFscCompilerPath`,
/// the assembly its `UsingTask` names, and, transitively, every property
/// read by a write (its value, its condition, its group's) of a name already
/// in the set. The names whose final value `project_compiler` checks directly
/// are kept but not followed: what feeds them cannot move the compiler without
/// moving their value.
fn compiler_choice_reads(sdk_dir: &Path) -> BTreeSet<String> {
    const CHECKED: &[&str] = &[
        "fsharppropsshim",
        "fsharptargetsshim",
        "usebundledfsharptargets",
    ];
    let texts: Vec<String> = compiler_choice_files(sdk_dir)
        .iter()
        .map(|f| host_fs::read_to_string(f).unwrap())
        .collect();
    let docs: Vec<roxmltree::Document<'_>> = texts
        .iter()
        .map(|t| roxmltree::Document::parse(t).expect("an SDK file parses"))
        .collect();
    let refs = |raw: &str| -> Vec<String> {
        borzoi_msbuild::test_support::property_references(raw)
            .into_iter()
            .map(str::to_ascii_lowercase)
            .collect()
    };
    let mut set = BTreeSet::new();
    let elements = || {
        docs.iter()
            .flat_map(|d| d.descendants().filter(|n| n.is_element()))
    };
    for node in elements() {
        let tag = node.tag_name().name();
        let attrs: &[&str] = match tag {
            "Fsc" => &[
                "ToolPath",
                "ToolExe",
                "DotnetFscCompilerPath",
                "SkipCompilerExecution",
            ],
            "Target" if node.attribute("Name") == Some("CoreCompile") => &["Condition"],
            "UsingTask" if node.attribute("TaskName") == Some("Fsc") => {
                &["AssemblyFile", "Condition"]
            }
            _ => &[],
        };
        for attr in attrs {
            set.extend(node.attribute(*attr).map(refs).unwrap_or_default());
        }
    }
    set.extend(CHECKED.iter().map(|s| s.to_string()));
    loop {
        let before = set.len();
        for node in elements() {
            let Some(group) = node.parent_element() else {
                continue;
            };
            let name = node.tag_name().name().to_ascii_lowercase();
            if group.tag_name().name() != "PropertyGroup"
                || !set.contains(&name)
                || CHECKED.contains(&name.as_str())
            {
                continue;
            }
            let text: String = node.descendants().filter_map(|n| n.text()).collect();
            for raw in [
                Some(text.as_str()),
                node.attribute("Condition"),
                group.attribute("Condition"),
            ]
            .into_iter()
            .flatten()
            {
                set.extend(refs(raw));
            }
        }
        if set.len() == before {
            return set;
        }
    }
}

/// [`COMPILER_SELECTORS`] covers every property each installed graded SDK reads
/// in choosing its compiler, but the names MSBuild reserves, which nothing
/// outside the SDK can set (`MSBuildThisFileDirectory` and the like).
#[test]
fn the_selectors_cover_what_each_sdk_reads_to_choose_its_compiler() {
    let selectors: BTreeSet<String> = COMPILER_SELECTORS
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let mut missing = Vec::new();
    for compiler in graded_compilers() {
        let sdk_dir = compiler.fsc.parent().unwrap().parent().unwrap();
        let reads = compiler_choice_reads(sdk_dir);
        eprintln!("SDK {}: the compiler choice reads {reads:?}", compiler.sdk);
        for name in reads {
            if !selectors.contains(&name)
                && !borzoi_msbuild::test_support::is_msbuild_reserved_name(&name)
            {
                missing.push(format!("SDK {}: {name}", compiler.sdk));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "the SDK reads these in choosing its compiler, and COMPILER_SELECTORS lacks them:\n{}",
        missing.join("\n")
    );
}

/// A refusal read from an untrusted `$(LangVersion)` is not reported: the
/// value the build holds may be one the compiler takes. Here the evaluation
/// keeps `7.0`, below the floor, but cannot decide the gate on the `8.0`
/// write after it.
#[test]
fn an_untrusted_langversion_reports_no_refusal() {
    let compiler = graded_compilers()
        .into_iter()
        .find(|c| SdkLanguageFacts::for_sdk(&c.sdk).unwrap().floor > LanguageVersion::V7_0)
        .expect("an installed graded SDK with a floor above F# 7.0");
    let dir = tempfile::tempdir().unwrap();
    let fsproj = pinned_project(dir.path(), &compiler.sdk, Some("7.0"), STRADDLING);
    let text = host_fs::read_to_string(&fsproj).unwrap();
    let text = text.replace(
        "</PropertyGroup>",
        r#"</PropertyGroup><PropertyGroup Condition="'É' == 'Ê'"><LangVersion>8.0</LangVersion></PropertyGroup>"#,
    );
    std::fs::write(&fsproj, &text).unwrap();
    let (_, env, _) = environments().remove(0);
    let mut workspace = crate::common::workspace(env.clone());
    let parsed = workspace.project(&fsproj).unwrap();
    assert!(parsed.property("LangVersion").untrusted_cause().is_some());
    assert_eq!(parsed.lang_version.as_deref(), Some("7.0"));
    assert!(
        workspace.lang_version_selection(&fsproj).refusal.is_some(),
        "the best guess is below the floor"
    );
    let diags = borzoi::fsproj_diagnostics::diagnostics_for(
        &text,
        &fsproj,
        &env,
        &workspace.build_properties(),
    );
    assert!(
        diags
            .iter()
            .all(|d| d.code != Some(lsp_types::NumberOrString::String("FS3880".to_string()))),
        "{diags:#?}"
    );
}

/// The environment-variable-shaped strings in `dll`'s UTF-16 literals, at
/// either byte alignment (a user-string heap entry starts wherever its length
/// prefix ends).
fn variable_literals(dll: &Path) -> BTreeSet<String> {
    let bytes = host_fs::read(dll).unwrap_or_else(|e| panic!("read {}: {e}", dll.display()));
    let shaped = |s: &str| {
        s.len() >= 4
            && s.starts_with(|c: char| c.is_ascii_uppercase())
            && s.contains('_')
            && !s.starts_with('_')
            && !s.ends_with('_')
            && !s.contains("__")
    };
    let mut found = BTreeSet::new();
    for offset in [0, 1] {
        let mut run = String::new();
        for pair in bytes[offset..].as_chunks::<2>().0 {
            let c = (pair[1] == 0)
                .then_some(pair[0] as char)
                .filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_');
            match c {
                Some(c) => run.push(c),
                None => {
                    if shaped(&run) {
                        found.insert(std::mem::take(&mut run));
                    }
                    run.clear();
                }
            }
        }
    }
    found
}

/// The variable-shaped strings in `FSharp.Build.dll` that choose no compiler.
const NOT_COMPILER_CHOICE: &[(&str, &str)] = &[
    (
        "DOTNET_HOST_PATH",
        "the shared host discovery, which finds a `dotnet` to run a compiler; the \
         props' read of it is a selector",
    ),
    ("DOTNET_MULTILEVEL_LOOKUP", "the same host discovery"),
    ("VS_VERSION_INFO", "the Win32 version resource's name"),
    (
        "BUILDING_WITH_LKG",
        "a preprocessor symbol in the source `FSharpEmbedResourceText` generates",
    ),
];

/// Every variable the SDK's `Fsc` task could read is accounted for: each
/// variable-shaped literal in each graded SDK's `FSharp.Build.dll` is in
/// [`COMPILER_ENVIRONMENT`] or known to choose no compiler, and each entry of
/// [`COMPILER_ENVIRONMENT`] is still read.
#[test]
fn every_variable_the_compile_task_reads_is_accounted_for() {
    let mut failures = Vec::new();
    for compiler in graded_compilers() {
        let literals = variable_literals(&compiler.fsc.with_file_name("FSharp.Build.dll"));
        eprintln!("SDK {}: FSharp.Build.dll names {literals:?}", compiler.sdk);
        for literal in &literals {
            let known = COMPILER_ENVIRONMENT.contains(&literal.as_str())
                || NOT_COMPILER_CHOICE.iter().any(|(name, _)| name == literal);
            if !known {
                failures.push(format!(
                    "SDK {}: FSharp.Build.dll names {literal}, which may choose the compiler: \
                     add it to COMPILER_ENVIRONMENT, or to NOT_COMPILER_CHOICE with the reason",
                    compiler.sdk
                ));
            }
        }
        for variable in COMPILER_ENVIRONMENT {
            if !literals.contains(*variable) {
                failures.push(format!(
                    "SDK {}: FSharp.Build.dll no longer names {variable}",
                    compiler.sdk
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The version the compiler is handed is read from the effective values, so
/// a global `LangVersion=?` (the compiler's version query) and a global
/// `OtherFlags` naming a version report no refusal either.
#[test]
fn a_global_carrier_reports_no_refusal() {
    let compiler = graded_compilers()
        .into_iter()
        .find(|c| SdkLanguageFacts::for_sdk(&c.sdk).unwrap().floor > LanguageVersion::V7_0)
        .expect("an installed graded SDK with a floor above F# 7.0");
    let (_, env, _) = environments().remove(0);
    for (project_lang, global, value) in [
        (None, "LangVersion", "?"),
        (Some("7.0"), "OtherFlags", "--langversion:8.0"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let fsproj = pinned_project(dir.path(), &compiler.sdk, project_lang, STRADDLING);
        let globals = HashMap::from([(global.to_string(), value.to_string())]);
        let workspace = crate::common::workspace_with_build_properties(env.clone(), globals);
        let text = host_fs::read_to_string(&fsproj).unwrap();
        let diags = borzoi::fsproj_diagnostics::diagnostics_for(
            &text,
            &fsproj,
            &env,
            &workspace.build_properties(),
        );
        assert!(
            diags.iter().all(|d| !matches!(
                &d.code,
                Some(lsp_types::NumberOrString::String(code)) if code == "FS0246" || code == "FS3880"
            )),
            "{global}={value}: {diags:#?}"
        );
    }
}

/// A project whose `<LangVersion>` the evaluation cannot pin parses at a
/// guess, and the fold holds that guess to every version the project's compiler
/// may check at: from its floor up, for every installed SDK and every
/// environment the floor depends on. Two files, each version-dependent only
/// below F# 8: `member _.M` (a recovery below F# 4.7), whose reading the fold
/// keeps only where the compiler refuses every version below 8.0, and a
/// closer whose tree moves across F# 6 (a shape band), which refuses the fold
/// everywhere else. So a 10.0.1xx compiler, which checks at F# 4.6, keeps the
/// whole ladder, and so do `SKIP_VERSION_SUPPORTED_CHECK=1` and an
/// `$(OtherFlags)` holding `--strict-indentation-`, which restores the
/// indentation rules of the versions below 8.0.
#[test]
fn a_guessed_version_is_held_to_the_versions_its_compiler_checks_at() {
    const SELF_ID: &str = "module M\ntype T() =\n    member _.M = 1\n";
    const RELAXED_CLOSER: &str = "module M\nlet x = (\n    1\n)\nlet y = 2\n";
    let (mut enforcing, mut lifted) = (0, 0);
    for compiler in installed_compilers() {
        if compiler.sdk.is_prerelease() {
            continue;
        }
        for ((route, env, skipped), switch) in environments()
            .into_iter()
            .flat_map(|env| [None, Some("--strict-indentation-")].map(|s| (env.clone(), s)))
        {
            let fold = |source: &str| {
                let dir = tempfile::tempdir().unwrap();
                let fsproj = pinned_project(dir.path(), &compiler.sdk, None, source);
                let flags = switch
                    .map(|s| format!("<OtherFlags>{s}</OtherFlags>"))
                    .unwrap_or_default();
                // A second write under a gate the evaluation cannot decide: the
                // version is a guess, the compiler's default.
                let text = host_fs::read_to_string(&fsproj).unwrap().replace(
                    "</PropertyGroup>",
                    &format!(
                        r#"{flags}</PropertyGroup><PropertyGroup Condition="'É' == 'Ê'"><LangVersion>9.0</LangVersion></PropertyGroup>"#
                    ),
                );
                std::fs::write(&fsproj, &text).unwrap();
                let mut workspace = crate::common::workspace(env.clone());
                assert!(
                    workspace
                        .project(&fsproj)
                        .unwrap()
                        .property("LangVersion")
                        .untrusted_cause()
                        .is_some(),
                    "the version is a guess"
                );
                let floor = workspace.compiler_floor_for_project(&fsproj);
                let mut sema = borzoi::semantic::SemanticState::new();
                let recovery = sema
                    .parses_for_project(&fsproj, &mut workspace, &borzoi::vfs::Vfs::new())
                    .map(|parses| parses.files()[0].recovery.clone());
                (floor, recovery)
            };
            let facts = SdkLanguageFacts::for_sdk(&compiler.sdk);
            let expected_floor = match facts {
                Some(facts) if !skipped && switch.is_none() => facts.floor,
                _ => LanguageVersion::MIN,
            };
            let enforced = expected_floor >= LanguageVersion::V8_0;
            if enforced {
                enforcing += 1;
            } else if facts.is_some() {
                lifted += 1;
            }
            let (floor, self_id) = fold(SELF_ID);
            let at = format!("SDK {} ({route}, OtherFlags {switch:?})", compiler.sdk);
            assert_eq!(floor, expected_floor, "{at}");
            let self_id = self_id.unwrap_or_else(|| panic!("{at}: `member _.M` folds"));
            assert_eq!(
                self_id == borzoi_sema::SyntaxRecovery::Reported([].into()),
                enforced,
                "{at}: `member _.M` keeps its reading iff the compiler refuses F# 4.6: \
                 {self_id:?}"
            );
            assert_eq!(
                matches!(self_id, borzoi_sema::SyntaxRecovery::Unretained { .. }),
                !enforced,
                "{at}: {self_id:?}"
            );
            let (_, relaxed) = fold(RELAXED_CLOSER);
            assert_eq!(
                relaxed.is_some(),
                enforced,
                "{at}: a tree that moves only across F# 6 folds iff the compiler refuses \
                 F# 6"
            );
        }
    }
    assert!(
        enforcing > 0,
        "no installed SDK enforces a floor of F# 8 to check the narrowed range with"
    );
    assert!(
        lifted > 0,
        "no installed graded SDK keeps the whole ladder to check it with"
    );
}

/// The compiler inherits the build's environment unchanged: no F# file of a
/// graded SDK hands the `Fsc` task an `EnvironmentVariables` (the `ToolTask`
/// parameter that adds variables to the compiler's process), so
/// `SKIP_VERSION_SUPPORTED_CHECK` reaches the compiler exactly when the
/// build's environment holds it, which is what `ProjectCompiler::floor` reads.
/// A project could pass one only by replacing `CoreCompile`, which
/// `project_compiler` declines.
#[test]
fn the_compile_task_hands_the_compiler_no_environment_of_its_own() {
    for compiler in graded_compilers() {
        let sdk_dir = compiler.fsc.parent().unwrap().parent().unwrap();
        for file in compiler_choice_files(sdk_dir) {
            let text = host_fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
            assert!(
                !text.contains("EnvironmentVariables"),
                "{} sets the compiler's environment: `ProjectCompiler::floor` must read it",
                file.display()
            );
        }
    }
}

/// The switch names `fsc --help` lists: each line's leading switch, its dashes
/// and argument syntax dropped (`--strict-indentation[+|-]` is
/// `strict-indentation`, `--@<file>` is `@`).
fn listed_switches(compiler: &Compiler) -> BTreeSet<String> {
    let help = run(compiler, &["--help".into()], false);
    help.lines()
        .filter_map(|line| {
            let switch = line.strip_prefix('-')?.trim_start_matches('-');
            let end = switch
                .find(|c: char| c.is_whitespace() || matches!(c, ':' | '<' | '[' | '+'))
                .unwrap_or(switch.len());
            (end > 0).then(|| switch[..end].to_string())
        })
        .collect()
}

/// Every switch each graded SDK's compiler lists is either one of
/// [`FEATURE_SWITCHES`] (or the `@` response file), which hold a guessed
/// version to the whole ladder, or known not to switch a feature apart from
/// the version. A compiler that adds a switch fails here until it is placed.
#[test]
fn every_compiler_switch_is_classified_for_the_floor() {
    let mut failures = Vec::new();
    for compiler in graded_compilers() {
        let listed = listed_switches(&compiler);
        assert!(
            listed.contains("langversion") && listed.len() > 30,
            "SDK {}: the help listing was not read: {listed:?}",
            compiler.sdk
        );
        for switch in listed {
            let classified = switch == "@"
                || FEATURE_SWITCHES.contains(&switch.as_str())
                || VERSION_NEUTRAL_SWITCHES.contains(&switch.as_str());
            if !classified {
                failures.push(format!(
                    "SDK {}: `--{switch}` is unclassified: add it to `FEATURE_SWITCHES` if it \
                     can turn a language feature on or off apart from the version, else to \
                     `VERSION_NEUTRAL_SWITCHES`",
                    compiler.sdk
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Each graded SDK's compiler has every switch in
/// [`UNLISTED_NEUTRAL_SWITCHES`], in the spellings that a project may use, and
/// with all of them on it checks indentation as strictly as without.
///
/// From F# 8 it's an error (FS0058) that the list in the source starts to the
/// left of the `|`, and `--strict-indentation-` makes it a warning. So the
/// source shows how strict the compiler is. The compiler of SDK 11 doesn't have
/// that switch: there is no less strict way to run it.
#[test]
fn the_unlisted_switches_leave_the_language_alone() {
    const SOURCE: &str =
        "module M\nlet f x =\n    match x with\n    | 1 -> [\n  1; 2 ]\n    | _ -> []\n";
    let said = |severity: &str, code: &str| BTreeSet::from([(severity.into(), code.into())]);
    let dir = tempfile::tempdir().expect("a temporary directory");
    let file = dir.path().join("M.fs");
    std::fs::write(&file, SOURCE).expect("write the source");
    let references = reference_assemblies();
    let mut can_be_lax = 0;
    for compiler in graded_compilers() {
        let core = compiler.fsc.with_file_name("FSharp.Core.dll");
        // Each message's severity and code.
        let messages = |switches: Vec<String>| -> BTreeSet<(String, String)> {
            let mut args = vec![
                OsString::from("--target:library"),
                OsString::from("--noframework"),
                OsString::from(format!("--out:{}", dir.path().join("M.dll").display())),
            ];
            for reference in std::iter::once(&core).chain(&references) {
                args.push(format!("-r:{}", reference.display()).into());
            }
            args.extend(switches.into_iter().map(OsString::from));
            args.push(file.clone().into());
            let output = run(&compiler, &args, false);
            let words: Vec<&str> = output
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|word| !word.is_empty())
                .collect();
            words
                .windows(2)
                .filter(|pair| {
                    pair[1]
                        .strip_prefix("FS")
                        .is_some_and(|n| n.len() == 4 && n.bytes().all(|b| b.is_ascii_digit()))
                })
                // "This option is for test purposes only": it's on the list
                // for that reason.
                .filter(|pair| pair[1] != "FS0075")
                .map(|pair| (pair[0].to_owned(), pair[1].to_owned()))
                .collect()
        };
        assert_eq!(
            messages(vec![]),
            said("error", "FS0058"),
            "SDK {}",
            compiler.sdk
        );
        for prefix in ["-", "/"] {
            let switches = UNLISTED_NEUTRAL_SWITCHES
                .iter()
                .map(|(name, argument)| {
                    let argument = match (*name, argument.is_empty()) {
                        ("o", _) => format!(":{}", dir.path().join(argument).display()),
                        ("r", _) => {
                            let path = references
                                .iter()
                                .find(|path| path.ends_with(argument))
                                .expect("the reference assembly");
                            format!(":{}", path.display())
                        }
                        (_, true) => String::new(),
                        (_, false) => format!(":{argument}"),
                    };
                    let prefix = match (prefix, name.len()) {
                        ("-", 2..) => "--",
                        _ => prefix,
                    };
                    format!("{prefix}{name}{argument}")
                })
                .collect();
            assert_eq!(
                messages(switches),
                said("error", "FS0058"),
                "SDK {} with {prefix}",
                compiler.sdk
            );
        }
        let lax = messages(vec!["--strict-indentation-".into()]);
        if lax == said("warning", "FS0058") {
            can_be_lax += 1;
        } else {
            // The switch is unknown.
            assert_eq!(lax, said("error", "FS0243"), "SDK {}", compiler.sdk);
        }
    }
    assert!(
        can_be_lax > 0,
        "no compiler shows what a less strict one says"
    );
}

/// The `Fsc` task parameters known not to carry a feature switch: everything
/// `CoreCompile` hands the task but the language version itself,
/// [`FEATURE_SWITCH_CARRIERS`] and [`FEATURE_SWITCH_ITEMS`].
const VERSION_NEUTRAL_PARAMETERS: &[&str] = &[
    "AlwaysInline",
    "BaseAddress",
    "ChecksumAlgorithm",
    "CodePage",
    "CompilerTools",
    "CompressMetadata",
    "DebugSymbols",
    "DebugType",
    "DefineConstants",
    "DelaySign",
    "Deterministic",
    "DisabledWarnings",
    "DocumentationFile",
    "DotnetFscCompilerPath",
    "Embed",
    "EmbedAllSources",
    "GenerateInterfaceFile",
    "HighEntropyVA",
    "KeyFile",
    "LCID",
    "NoFramework",
    "NoInterfaceData",
    "NoOptimizationData",
    "Nullable",
    "Optimize",
    "OutputAssembly",
    "OutputRefAssembly",
    "ParallelCompilation",
    "PathMap",
    "PdbFile",
    "Platform",
    "Prefer32Bit",
    "PreferredUILang",
    "ProvideCommandLineArgs",
    "PublicSign",
    "RealSig",
    "RefOnly",
    "ReferencePath",
    "References",
    "ReflectionFree",
    "Resources",
    "SkipCompilerExecution",
    "SourceLink",
    "Sources",
    "SubsystemVersion",
    "Tailcalls",
    "TargetProfile",
    "TargetType",
    "ToolExe",
    "ToolPath",
    "TreatWarningsAsErrors",
    "UseStandardResourceNames",
    "Utf8Output",
    "VersionFile",
    "VisualStudioStyleErrors",
    "WarnOn",
    "WarningLevel",
    "WarningsAsErrors",
    "WarningsNotAsErrors",
    "Win32IconFile",
    "Win32ManifestFile",
    "Win32ResourceFile",
];

/// Every parameter each graded SDK's `CoreCompile` hands its `Fsc` task is the
/// language version, one of [`FEATURE_SWITCH_CARRIERS`] or
/// [`FEATURE_SWITCH_ITEMS`], or known not to carry a feature switch; each
/// carrier is read from the property or item type of its name, and no file of
/// the SDK defines an item of a type in `FEATURE_SWITCH_ITEMS`. A parameter an
/// SDK adds fails here until it is placed.
#[test]
fn every_compile_task_parameter_is_classified_for_the_floor() {
    let mut failures = Vec::new();
    for compiler in graded_compilers() {
        let targets = compiler.fsc.with_file_name("Microsoft.FSharp.Targets");
        let text = host_fs::read_to_string(&targets)
            .unwrap_or_else(|e| panic!("read {}: {e}", targets.display()));
        let doc = roxmltree::Document::parse(&text)
            .unwrap_or_else(|e| panic!("parse {}: {e}", targets.display()));
        let tasks: Vec<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name("Fsc") && n.ancestors().any(|a| a.has_tag_name("Target")))
            .collect();
        assert_eq!(tasks.len(), 1, "SDK {}: one `Fsc` task", compiler.sdk);
        for attribute in tasks[0].attributes() {
            let name = attribute.name();
            if name == "Condition" || name == "LangVersion" {
                continue;
            }
            let carrier = FEATURE_SWITCH_CARRIERS.contains(&name);
            if carrier || FEATURE_SWITCH_ITEMS.contains(&name) {
                // `OtherFlags` is handed `$(FscOtherFlags)`, which `CoreCompile`
                // copies from `$(OtherFlags)` just before.
                let read = match (name, carrier) {
                    ("OtherFlags", _) => "$(FscOtherFlags)".to_string(),
                    (_, true) => format!("$({name})"),
                    (_, false) => format!("@({name})"),
                };
                if attribute.value().trim() != read {
                    failures.push(format!(
                        "SDK {}: `{name}` is handed {:?}, not {read}",
                        compiler.sdk,
                        attribute.value()
                    ));
                }
                continue;
            }
            if !VERSION_NEUTRAL_PARAMETERS.contains(&name) {
                failures.push(format!(
                    "SDK {}: `Fsc` parameter `{name}` is unclassified: add it to \
                     `FEATURE_SWITCH_CARRIERS` if it can pass a switch that turns a language \
                     feature on or off apart from the version, else to \
                     `VERSION_NEUTRAL_PARAMETERS`",
                    compiler.sdk
                ));
            }
        }
        let sdk_dir = compiler.fsc.parent().unwrap().parent().unwrap();
        for file in msbuild_files_under(sdk_dir) {
            let text = host_fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
            for item in FEATURE_SWITCH_ITEMS {
                if text.contains(&format!("<{item}"))
                    || text.contains(&format!("ItemName=\"{item}\""))
                {
                    failures.push(format!(
                        "SDK {}: {} defines `{item}` items: `feature_switch_doubt` must read \
                         the SDK's own",
                        compiler.sdk,
                        file.display()
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Every MSBuild props and targets file under `dir`, at any depth.
fn msbuild_files_under(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in
            host_fs::read_dir(&dir).unwrap_or_else(|e| panic!("list {}: {e}", dir.display()))
        {
            let path = entry.unwrap().path();
            if path.host_is_dir() {
                pending.push(path);
            } else {
                let lower = path.to_string_lossy().to_ascii_lowercase();
                if lower.ends_with(".props") || lower.ends_with(".targets") {
                    files.push(path);
                }
            }
        }
    }
    files
}

/// What a route to a feature switch does, as the build and the server see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SwitchVerdict {
    /// The build hands the compiler a feature switch, and the server doubts the
    /// version.
    Doubted,
    /// The build hands the compiler none, and the server trusts the version.
    Neutral,
    /// The build hands the compiler a feature switch the evaluation shows no
    /// sign of, and the server trusts the version: a name the build computes,
    /// the boundary `sdk_language`'s module docs state.
    Unmodelled,
}

/// One way a project may hand the compiler a feature switch: a project body
/// fragment, a `Directory.Build.props` fragment, the compiler switch it needs
/// (a compiler that does not list it is not asked), the `<LangVersion>`, and
/// whether the build skips the compiler's support check.
struct SwitchRoute {
    name: &'static str,
    body: &'static str,
    props: &'static str,
    needs: &'static str,
    lang: Option<&'static str>,
    support_check_skipped: bool,
    verdict: SwitchVerdict,
}

const fn route(
    name: &'static str,
    body: &'static str,
    props: &'static str,
    needs: &'static str,
    verdict: SwitchVerdict,
) -> SwitchRoute {
    SwitchRoute {
        name,
        body,
        props,
        needs,
        lang: None,
        support_check_skipped: false,
        verdict,
    }
}

/// Every route to a feature switch a project can take, each spelling the
/// `Fsc` task reads differently, and the neighbours that pass none.
const SWITCH_ROUTES: &[SwitchRoute] = &[
    route(
        "nothing",
        "",
        "",
        "strict-indentation",
        SwitchVerdict::Neutral,
    ),
    route(
        "version-neutral OtherFlags",
        "<PropertyGroup><OtherFlags>$(OtherFlags) --warnon:3390 --optimize-</OtherFlags></PropertyGroup>",
        "",
        "strict-indentation",
        SwitchVerdict::Neutral,
    ),
    route(
        "neutral OtherFlags that start with a slash",
        "<PropertyGroup><OtherFlags>/nooptimizationdata /O-</OtherFlags></PropertyGroup>",
        "",
        "strict-indentation",
        SwitchVerdict::Neutral,
    ),
    route(
        "OtherFlags defining a symbol by a short name",
        "<PropertyGroup><OtherFlags>-d:X /d:Y</OtherFlags></PropertyGroup>",
        "",
        "strict-indentation",
        SwitchVerdict::Neutral,
    ),
    route(
        "a quoted path that holds a switch",
        "<PropertyGroup><OtherFlags>--doc:&quot;a --strict-indentation-.xml&quot;</OtherFlags></PropertyGroup>",
        "",
        "strict-indentation",
        SwitchVerdict::Neutral,
    ),
    route(
        "a switch that starts with a slash",
        "<PropertyGroup><OtherFlags>/strict-indentation-</OtherFlags></PropertyGroup>",
        "",
        "strict-indentation",
        SwitchVerdict::Doubted,
    ),
    route(
        "a switch after a line break in quotes",
        "<PropertyGroup><OtherFlags>&quot;--warnon:1182&#10;--strict-indentation-&quot;</OtherFlags></PropertyGroup>",
        "",
        "strict-indentation",
        SwitchVerdict::Doubted,
    ),
    route(
        "an item of another type",
        r#"<ItemGroup><DisabledWarnings Include="FS0044" /></ItemGroup>"#,
        "",
        "strict-indentation",
        SwitchVerdict::Neutral,
    ),
    route(
        "OtherFlags",
        "<PropertyGroup><OtherFlags>--strict-indentation-</OtherFlags></PropertyGroup>",
        "",
        "strict-indentation",
        SwitchVerdict::Doubted,
    ),
    route(
        "OtherFlags appended to",
        "<PropertyGroup><OtherFlags>$(OtherFlags) --warnon:3390 --strict-indentation-</OtherFlags></PropertyGroup>",
        "",
        "strict-indentation",
        SwitchVerdict::Doubted,
    ),
    route(
        "OtherFlags with a single dash",
        "<PropertyGroup><OtherFlags>-strict-indentation-</OtherFlags></PropertyGroup>",
        "",
        "strict-indentation",
        SwitchVerdict::Doubted,
    ),
    route(
        "OtherFlags spliced by a quote",
        "<PropertyGroup><OtherFlags>--strict-&quot;&quot;indentation-</OtherFlags></PropertyGroup>",
        "",
        "strict-indentation",
        SwitchVerdict::Doubted,
    ),
    route(
        "OtherFlags quoted whole",
        "<PropertyGroup><OtherFlags>&quot;--strict-indentation-&quot;</OtherFlags></PropertyGroup>",
        "",
        "strict-indentation",
        SwitchVerdict::Doubted,
    ),
    route(
        "OtherFlags naming a response file",
        "<PropertyGroup><OtherFlags>@$(MSBuildProjectDirectory)/switches.rsp</OtherFlags></PropertyGroup>",
        "",
        "strict-indentation",
        SwitchVerdict::Doubted,
    ),
    route(
        "OtherFlags in Directory.Build.props",
        "",
        "<PropertyGroup><OtherFlags>--strict-indentation-</OtherFlags></PropertyGroup>",
        "strict-indentation",
        SwitchVerdict::Doubted,
    ),
    SwitchRoute {
        lang: Some("7.0"),
        support_check_skipped: true,
        ..route(
            "OtherFlags enforcing strict indentation below F# 8",
            "<PropertyGroup><OtherFlags>--strict-indentation+</OtherFlags></PropertyGroup>",
            "",
            "strict-indentation",
            SwitchVerdict::Doubted,
        )
    },
    route(
        "OtherFlags disabling a feature",
        "<PropertyGroup><OtherFlags>--disableLanguageFeature:StrictIndentation</OtherFlags></PropertyGroup>",
        "",
        "disableLanguageFeature",
        SwitchVerdict::Doubted,
    ),
    route(
        "a DisabledLanguageFeatures item",
        r#"<ItemGroup><DisabledLanguageFeatures Include="StrictIndentation" /></ItemGroup>"#,
        "",
        "disableLanguageFeature",
        SwitchVerdict::Doubted,
    ),
    route(
        "a DisabledLanguageFeatures item in Directory.Build.props",
        "",
        r#"<ItemGroup><DisabledLanguageFeatures Include="StrictIndentation" /></ItemGroup>"#,
        "disableLanguageFeature",
        SwitchVerdict::Doubted,
    ),
    route(
        "a target writing OtherFlags",
        r#"<Target Name="Switch" BeforeTargets="CoreCompile"><PropertyGroup><OtherFlags>$(OtherFlags) --strict-indentation-</OtherFlags></PropertyGroup></Target>"#,
        "",
        "strict-indentation",
        SwitchVerdict::Doubted,
    ),
    route(
        "a task output writing OtherFlags",
        r#"<Target Name="Switch" BeforeTargets="CoreCompile"><CreateProperty Value="--strict-indentation-"><Output TaskParameter="Value" PropertyName="OtherFlags" /></CreateProperty></Target>"#,
        "",
        "strict-indentation",
        SwitchVerdict::Doubted,
    ),
    route(
        "a target adding a DisabledLanguageFeatures item",
        r#"<Target Name="Switch" BeforeTargets="CoreCompile"><ItemGroup><DisabledLanguageFeatures Include="StrictIndentation" /></ItemGroup></Target>"#,
        "",
        "disableLanguageFeature",
        SwitchVerdict::Doubted,
    ),
    route(
        "a target writing a computed name",
        r#"<ItemGroup><Carrier Include="OtherFlags" /></ItemGroup><Target Name="Switch" BeforeTargets="CoreCompile"><CreateProperty Value="--strict-indentation-"><Output TaskParameter="Value" PropertyName="%(Carrier.Identity)" /></CreateProperty></Target>"#,
        "",
        "strict-indentation",
        SwitchVerdict::Unmodelled,
    ),
];

/// A file whose parse the language rules may shape, but whose tree is the same
/// at every band of the version ladder: the end-of-file cascade absorbs the
/// strict-indentation abort.
const MID_EDIT: &str = "module M =\n";

/// The environment `route` builds in: the test's own, with the support check
/// skipped or not as the route says.
fn env_of(route: &SwitchRoute) -> SdkDiscoveryEnv {
    environments()
        .into_iter()
        .find(|(_, _, skipped)| *skipped == route.support_check_skipped)
        .map(|(_, env, _)| env)
        .unwrap()
}

/// The arguments the build of `fsproj` hands its compiler, read from
/// `CoreCompile` with the compiler's run skipped (as a design-time build
/// reads them), after a restore.
fn compiler_arguments(fsproj: &Path) -> Vec<String> {
    let mut cmd = Command::new("dotnet");
    cmd.current_dir(fsproj.parent().unwrap())
        .arg("msbuild")
        .arg(fsproj)
        .args([
            "-restore",
            "-nologo",
            "-nodeReuse:false",
            "-t:CoreCompile",
            "-p:SkipCompilerExecution=true",
            "-p:ProvideCommandLineArgs=true",
            "-getItem:FscCommandLineArgs",
        ])
        .env_remove("SKIP_VERSION_SUPPORTED_CHECK");
    let output = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(300))
        .run()
        .unwrap_or_else(|e| panic!("dotnet msbuild {}: {e}", fsproj.display()));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "dotnet msbuild -getItem output is not JSON ({e}):\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    json["Items"]["FscCommandLineArgs"]
        .as_array()
        .unwrap_or_else(|| panic!("no FscCommandLineArgs in {json}"))
        .iter()
        .map(|item| item["Identity"].as_str().unwrap().to_string())
        .collect()
}

/// The error and warning codes `compiler` reports parsing `file` with `args`,
/// with its support check skipped, so that it checks at any version it lists.
fn parse_codes(compiler: &Compiler, args: &[String], file: &Path) -> Vec<String> {
    let mut args: Vec<OsString> = args.iter().map(OsString::from).collect();
    args.push("--parseonly".into());
    args.push(file.as_os_str().to_owned());
    let output = run(compiler, &args, true);
    let mut codes: Vec<String> = output
        .lines()
        .filter_map(|line| {
            let (_, rest) = line
                .split_once("error FS")
                .or_else(|| line.split_once("warning FS"))?;
            Some(rest.chars().take_while(char::is_ascii_digit).collect())
        })
        .filter(|code| code != "0075")
        .collect();
    codes.sort();
    codes
}

/// A trusted `<LangVersion>` stops being the version the server parses by
/// wherever the evaluation shows the build may switch a language feature apart
/// from it: every route in [`SWITCH_ROUTES`], on every graded SDK whose
/// compiler takes the switch. Each route is held to the real build twice: the
/// arguments `CoreCompile` hands the compiler carry a feature switch exactly
/// where the route is meant to pass one, and that compiler, given those
/// arguments, reads a file that straddles F# 8 otherwise than at the version
/// alone. So under each doubted route a claim made at the version would be
/// wrong, and the server makes none: the file refuses the fold. Under a neutral
/// neighbour the same file folds. A computed name passes a switch the server
/// does not see, which is pinned as the stated boundary.
#[test]
fn a_feature_switch_doubts_a_trusted_version() {
    let (mut doubted, mut neutral) = (0, 0);
    for compiler in graded_compilers() {
        let listed = listed_switches(&compiler);
        for route in SWITCH_ROUTES {
            if !listed.contains(route.needs) {
                continue;
            }
            let at = format!("SDK {} ({})", compiler.sdk, route.name);
            let dir = tempfile::tempdir().unwrap();
            let fsproj = pinned_project(dir.path(), &compiler.sdk, route.lang, STRADDLING);
            let text = host_fs::read_to_string(&fsproj).unwrap();
            let text = text
                .replace(
                    "</PropertyGroup>",
                    "<DisableImplicitFSharpCoreReference>true</DisableImplicitFSharpCoreReference></PropertyGroup>",
                )
                .replace("</Project>", &format!("{}\n</Project>", route.body));
            std::fs::write(&fsproj, text).unwrap();
            std::fs::write(
                dir.path().join("Directory.Build.props"),
                format!("<Project>{}</Project>", route.props),
            )
            .unwrap();
            std::fs::write(dir.path().join("switches.rsp"), "--strict-indentation-\n").unwrap();

            let mut workspace = crate::common::workspace(env_of(route));
            let parsed = workspace.project(&fsproj).unwrap().clone();
            assert!(
                parsed.property("LangVersion").untrusted_cause().is_none(),
                "{at}: the version is established"
            );
            let selection = workspace.lang_version_selection(&fsproj);
            assert_eq!(selection.refusal, None, "{at}");
            let doubt = LangVersionDoubt::of(&parsed, &selection);
            let mut sema = borzoi::semantic::SemanticState::new();
            let folds = sema
                .parses_for_project(&fsproj, &mut workspace, &borzoi::vfs::Vfs::new())
                .is_some();

            let arguments = compiler_arguments(&fsproj);
            // The compiler reads them from a file, one to a line.
            let switches: Vec<String> = arguments
                .iter()
                .flat_map(|arg| arg.lines())
                .filter(|arg| {
                    arg.starts_with('@')
                        || FEATURE_SWITCHES
                            .iter()
                            .any(|switch| arg.trim_start_matches(['-', '/']).starts_with(switch))
                })
                .map(str::to_string)
                .collect();
            let version: Vec<String> = route
                .lang
                .map(|lang| vec![format!("--langversion:{lang}")])
                .unwrap_or_default();
            let passes = !switches.is_empty();
            assert_eq!(
                passes,
                route.verdict != SwitchVerdict::Neutral,
                "{at}: the build hands the compiler {switches:?} of {arguments:?}"
            );
            if passes {
                let source = dir.path().join("A.fs");
                let alone = parse_codes(&compiler, &version, &source);
                let switched = parse_codes(
                    &compiler,
                    &[version.clone(), switches.clone()].concat(),
                    &source,
                );
                assert_ne!(
                    alone, switched,
                    "{at}: {switches:?} moves nothing the compiler reports on the probe"
                );
            }

            match route.verdict {
                SwitchVerdict::Doubted => {
                    doubted += 1;
                    assert!(doubt.is_some(), "{at}: the version is doubted");
                    assert!(!folds, "{at}: the straddling file refuses the fold");
                }
                SwitchVerdict::Neutral | SwitchVerdict::Unmodelled => {
                    neutral += 1;
                    assert_eq!(doubt, None, "{at}");
                    assert!(
                        folds,
                        "{at}: the straddling file folds at the trusted version"
                    );
                }
            }
            // A tree the language rules may shape that agrees at every band of
            // the ladder (the end-of-file cascade of a mid-edit `module M =`)
            // still speaks for no set of rules off it.
            std::fs::write(dir.path().join("A.fs"), MID_EDIT).unwrap();
            let mut workspace = crate::common::workspace(env_of(route));
            let mut sema = borzoi::semantic::SemanticState::new();
            assert_eq!(
                sema.parses_for_project(&fsproj, &mut workspace, &borzoi::vfs::Vfs::new())
                    .is_some(),
                route.verdict != SwitchVerdict::Doubted,
                "{at}: a mid-edit file folds iff the version is not doubted"
            );
        }
    }
    assert!(
        doubted > 0 && neutral > 0,
        "no installed graded SDK took a route"
    );
}
