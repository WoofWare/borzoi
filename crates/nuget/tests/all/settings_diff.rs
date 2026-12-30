//! Check that Borzoi and NuGet choose the same global packages folder.
//!
//! Give both readers the same project, user and machine-wide settings.
//! When Borzoi answers, check the folder and the order of the config
//! files it read against NuGet's answer.
//!
//! NuGet can reject an item in a section that Borzoi skips. Remove each
//! such item as NuGet reports it and try again. Borzoi's answer must
//! stay the same after each removal, and NuGet must eventually agree.
//!
//! For example, a case can put a named pipe where NuGet looks for
//! `NuGet.Config`. We skip the call to NuGet because it would wait for a
//! writer. Borzoi must still decline the lookup within the time limit.
//!
//! Run `cargo test -p borzoi-nuget --test all settings_diff::` for the
//! regular checks. Add `-- --ignored` for the larger sweep.
//! `BORZOI_SETTINGS_CASES` overrides the number of cases per seed.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use borzoi_nuget::settings::{
    FolderOrigin, GlobalPackagesFolder, GlobalPackagesFolderDecline, global_packages_folder,
};
use borzoi_oracle_harness::hostile::census::Census;
use borzoi_oracle_harness::hostile::fs::{State, Unmakeable};
use borzoi_oracle_harness::hostile::name::{self, Name, Rendered};
use borzoi_oracle_harness::hostile::{self, Dimension, Entry, env, xml};
use serde_json::{Value, json};

use crate::common::{EnvironmentChange, Oracle, SplitMix64};

/// The census of hostile values this harness runs.
const CENSUS: &str = "settings";

/// The command that regenerates the census's manifest.
const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-nuget --test all settings_diff::";

/// Set or remove each of these variables on every request so a previous
/// case can't affect the result.
const CASE_VARIABLES: &[&str] = &[
    "NUGET_PACKAGES",
    "BORZOI_GPF_A",
    "BORZOI_GPF_B",
    "BORZOI_GPF_EMPTY",
];

/// The variables NuGet reads to find the folders, fixed per oracle.
const FIXED_VARIABLES: &[&str] = &[
    "DOTNET_CLI_HOME",
    "HOME",
    "NUGET_PACKAGES",
    "NUGET_COMMON_APPLICATION_DATA",
];

/// NuGet reads these variables once per process. Start a separate oracle
/// when a test needs a different value.
const PROCESS_VARIABLES: &[&str] = &["DOTNET_CLI_HOME", "HOME", "NUGET_COMMON_APPLICATION_DATA"];

/// Why NuGet gives no answer where it opens a FIFO as a config file.
const OPENS_A_FIFO: &str = "NuGet opens the FIFO as a config file and waits for a writer";

/// A running NuGet oracle and the temporary directory for its test cases.
struct Harness {
    oracle: Oracle,
    /// The environment the oracle child holds before a request's changes.
    environment: BTreeMap<OsString, OsString>,
    base: PathBuf,
    /// Makes the hostile file-system states, under `base`.
    hostile: hostile::fs::HostileFs,
    _dir: tempfile::TempDir,
}

impl Harness {
    /// Run NuGet with a temporary home. Set `cli_home` to test the
    /// `DOTNET_CLI_HOME` override. On Linux the machine-wide config files
    /// also live under our temporary directory.
    fn spawn(cli_home: bool) -> Harness {
        Harness::spawn_with(cli_home, &[], &[])
    }

    /// Override the default variables with `fixed`. Use `process` for
    /// settings .NET reads at startup, such as the locale.
    fn spawn_with(
        cli_home: bool,
        fixed: &[(&'static str, &'static str)],
        process: &[(&'static str, &'static str)],
    ) -> Harness {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = std::fs::canonicalize(dir.path()).expect("canonical temp dir");
        let (base, aside) = (root.join("b"), root.join("aside"));
        std::fs::create_dir(&base).expect("create the base");
        std::fs::create_dir(&aside).expect("create the directory aside");
        let text = |path: PathBuf| path.to_str().expect("UTF-8 temp dir").to_owned();
        let home = text(base.join("home"));
        let cli = text(base.join("cli-home"));
        let common = text(base.join("common"));
        let mut changes: Vec<EnvironmentChange<'_>> = FIXED_VARIABLES
            .iter()
            .chain(CASE_VARIABLES)
            .map(|name| EnvironmentChange::Unset(name))
            .collect();
        changes.push(EnvironmentChange::Set("HOME", &home));
        changes.push(EnvironmentChange::Set(
            "NUGET_COMMON_APPLICATION_DATA",
            &common,
        ));
        if cli_home {
            changes.push(EnvironmentChange::Set("DOTNET_CLI_HOME", &cli));
        }
        changes.extend(
            fixed
                .iter()
                .map(|(name, value)| EnvironmentChange::Set(name, value)),
        );
        let mut environment: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
        for change in &changes {
            match change {
                EnvironmentChange::Set(name, value) => {
                    environment.insert(OsString::from(name), OsString::from(value));
                }
                EnvironmentChange::Unset(name) => {
                    environment.remove(OsStr::new(name));
                }
            }
        }
        for (name, value) in process {
            environment.insert(OsString::from(name), OsString::from(value));
        }
        let oracle = if process.is_empty() {
            Oracle::spawn_with_changes(&changes)
        } else {
            // Every change in the process environment too, applied in order
            // before the process's own variables: an oracle started this way
            // makes no change from inside.
            let mut all: Vec<(String, Option<String>)> = changes
                .iter()
                .map(|change| match change {
                    EnvironmentChange::Set(name, value) => {
                        ((*name).to_owned(), Some((*value).to_owned()))
                    }
                    EnvironmentChange::Unset(name) => ((*name).to_owned(), None),
                })
                .collect();
            all.extend(
                process
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), Some((*value).to_owned()))),
            );
            Oracle::spawn_with_process_environment(&all)
        };
        Harness {
            oracle,
            environment,
            hostile: hostile::fs::HostileFs::over(&base, &aside),
            base,
            _dir: dir,
        }
    }
}

/// An entry to create under the temporary directory before writing the files.
#[derive(Debug, Clone)]
struct Placement {
    dir: String,
    name: Rendered,
    state: State,
    /// Bytes to write to the file or to the target of a symbolic link.
    content: Vec<u8>,
}

/// The project directory, files and environment for one lookup.
#[derive(Debug, Clone)]
struct Case {
    files: Vec<(String, Vec<u8>)>,
    /// Did we generate an invalid item in a section Borzoi skips?
    unread_fault: bool,
    /// Directories to create before writing files. For example, .NET may
    /// ignore `HOME` if the directory doesn't exist.
    folders: Vec<&'static str>,
    variables: Vec<(&'static str, Option<String>)>,
    root: String,
    /// The hostile states, made before everything else.
    placements: Vec<Placement>,
    /// The hostile dimensions drawn into the case.
    hostile: BTreeSet<Dimension>,
    /// Why we can't call NuGet, if doing so would hang or write outside
    /// the test directory. Borzoi must decline in these cases.
    unanswerable: Option<&'static str>,
    /// Path where NuGet expects the user config, relative to the test
    /// directory. It may differ in case from the file we wrote.
    user_config: String,
}

impl Case {
    /// Start with a project under `tree/l0` and an empty user config.
    /// Removing that file would test whether Borzoi declines the lookup.
    fn empty() -> Case {
        Case {
            files: vec![(USER_CONFIG.to_owned(), b"<configuration />\n".to_vec())],
            unread_fault: false,
            folders: vec!["home"],
            variables: vec![
                ("NUGET_PACKAGES", None),
                ("BORZOI_GPF_A", None),
                ("BORZOI_GPF_B", Some("sub".to_owned())),
                ("BORZOI_GPF_EMPTY", Some(String::new())),
            ],
            root: "tree/l0".to_owned(),
            placements: Vec::new(),
            hostile: BTreeSet::new(),
            unanswerable: None,
            user_config: USER_CONFIG.to_owned(),
        }
    }

    /// Set `name` for the case's request, replacing a value it had.
    fn set_variable(&mut self, name: &'static str, value: Option<String>) {
        self.variables.retain(|(existing, _)| *existing != name);
        self.variables.push((name, value));
    }

    fn describe(&self) -> String {
        let files: Vec<String> = self
            .files
            .iter()
            .map(|(path, bytes)| format!("--- {path}\n{}", String::from_utf8_lossy(bytes)))
            .collect();
        format!(
            "root {}\nvariables {:?}\nhostile {:?}\nplacements {:?}\n{}",
            self.root,
            self.variables,
            self.hostile,
            self.placements,
            files.join("\n")
        )
    }
}

/// What happened when we compared the two readers.
#[derive(Debug)]
enum Verdict {
    Committed(GlobalPackagesFolder),
    /// NuGet agreed after we removed invalid items from sections Borzoi
    /// skips. Each reply follows one removal. The last gives the folder.
    CommittedAfterRepairs(Vec<Value>),
    /// Borzoi declined the lookup. If NuGet threw an exception, record
    /// its type and the start of its message.
    Declined {
        decline: GlobalPackagesFolderDecline,
        nuget_threw: Option<String>,
    },
    /// The model declined a case NuGet gives no answer to.
    DeclinedUnanswerable,
    /// The platform couldn't create a file system entry the test required.
    Unmade(Unmakeable),
}

/// Run the lookup on a separate thread. Panic after two minutes if a
/// read blocks, for example on a named pipe.
fn model_within_deadline(
    root: PathBuf,
    environment: BTreeMap<OsString, OsString>,
) -> Result<GlobalPackagesFolder, GlobalPackagesFolderDecline> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(global_packages_folder(&root, &environment));
    });
    match receiver.recv_timeout(Duration::from_secs(120)) {
        Ok(answer) => answer,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            panic!("the model did not answer within two minutes: some read blocked")
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => panic!("the model panicked"),
    }
}

/// Recreate the files and directories for one case from scratch.
fn lay_out(harness: &mut Harness, case: &Case) -> Result<(), Unmakeable> {
    for folder in ["tree", "home", "cli-home", "common"] {
        let path = harness.base.join(folder);
        if path.exists() {
            std::fs::remove_dir_all(&path).expect("clean the case tree");
        }
    }
    for placement in &case.placements {
        harness.hostile.place(
            &placement.dir,
            &placement.name,
            placement.state,
            &placement.content,
        )?;
    }
    std::fs::create_dir_all(harness.base.join(&case.root)).expect("create the root");
    for folder in &case.folders {
        std::fs::create_dir_all(harness.base.join(folder)).expect("create a folder");
    }
    for (path, bytes) in &case.files {
        let path = harness.base.join(path);
        std::fs::create_dir_all(path.parent().expect("a file has a folder")).expect("mkdir");
        std::fs::write(&path, bytes).expect("write a config file");
    }
    Ok(())
}

/// Try to remove one invalid `<add>` from a section Borzoi skips.
/// Return `true` if we found a matching item in the file NuGet named
/// and recreated the test files without that item.
fn repair_unread_item(
    harness: &mut Harness,
    case: &mut Case,
    files: &[PathBuf],
    failure: &Value,
) -> bool {
    if failure["stage"] != "settings"
        || failure["exceptionType"] != "NuGet.Configuration.NuGetConfigurationException"
    {
        return false;
    }
    let message = failure["message"].as_str().expect("settings diagnostic");
    let Some(attribute) = ["key", "value"].into_iter().find(|name| {
        message.contains(&format!(
            "Missing required attribute '{name}' in element 'add'"
        ))
    }) else {
        return false;
    };
    let base = &harness.base;
    let Some(path) = files.iter().find(|path| {
        path.starts_with(base) && message.ends_with(&format!("Path: '{}'.", path.display()))
    }) else {
        return false;
    };
    // Repair the generated bytes and lay them out again to preserve
    // read-only states and links. The last write wins on a volume that
    // takes distinct spellings for the same file.
    let target = std::fs::canonicalize(path).unwrap();
    let placements = case.placements.iter_mut().map(|p| {
        (
            base.join(&p.dir).join(p.name.component().unwrap()),
            &mut p.content,
        )
    });
    let files = case
        .files
        .iter_mut()
        .map(|(path, bytes)| (base.join(path), bytes));
    let (_, bytes) = placements
        .chain(files)
        .rev()
        .find(|(path, _)| std::fs::canonicalize(path).is_ok_and(|p| p == target))
        .expect("NuGet named a generated file");
    let text = std::str::from_utf8(bytes).expect("the model read UTF-8");
    let doc = roxmltree::Document::parse(text).expect("the model read well-formed XML");
    let sections = doc
        .root_element()
        .children()
        .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("config"));
    for (i, section) in sections.enumerate() {
        if i == 0 && section.has_tag_name("config") {
            continue;
        }
        if let Some(item) = section
            .children()
            .find(|n| n.has_tag_name("add") && n.attribute(attribute).is_none())
        {
            bytes.drain(item.range());
            lay_out(harness, case).expect("recreate the original file states");
            return true;
        }
    }
    false
}

/// Compare both readers on this case. Also report whether the user
/// config existed before NuGet could create it.
fn grade(harness: &mut Harness, case: &Case) -> (Verdict, bool) {
    if let Err(refusal) = lay_out(harness, case) {
        return (Verdict::Unmade(refusal), false);
    }
    let root = harness.base.join(&case.root);
    let mut environment = harness.environment.clone();
    for (name, value) in &case.variables {
        match value {
            Some(value) => environment.insert(OsString::from(name), OsString::from(value)),
            None => environment.remove(OsStr::new(name)),
        };
    }
    // Ask Borzoi first. NuGet can create a missing user config, but
    // Borzoi must decline if the file was missing at the start.
    let ours = model_within_deadline(root.clone(), environment.clone());
    // Check the actual path. On a case-insensitive file system a
    // different spelling may already name this file.
    let user_config = harness.base.join(&case.user_config).is_file();
    assert!(
        user_config || ours.is_err(),
        "Borzoi returned {ours:?} without a user config\n{}",
        case.describe()
    );
    if let Some(why) = case.unanswerable {
        assert!(
            ours.is_err(),
            "Borzoi returned {ours:?} when NuGet couldn't answer ({why})\n{}",
            case.describe()
        );
        return (Verdict::DeclinedUnanswerable, user_config);
    }
    let request = json!({
        "op": "globalPackagesFolder",
        "root": root.to_str().expect("UTF-8"),
        "environment": case.variables.iter().map(|(name, value)| json!([name, value])).collect::<Vec<_>>(),
    });
    let theirs = harness.oracle.request(&request);
    let describe = || format!("{}\nNuGet: {theirs}", case.describe());
    let answered = theirs["ok"].as_bool().expect("ok is a bool");
    let verdict = match ours {
        Ok(committed) => {
            let mut replays = Vec::new();
            let mut answer = &theirs;
            let mut repaired = None;
            while !answer["ok"].as_bool().expect("ok is a bool") {
                assert!(
                    case.unread_fault
                        && repair_unread_item(
                            harness,
                            repaired.get_or_insert_with(|| case.clone()),
                            &committed.config_files,
                            answer
                        ),
                    "Borzoi chose {committed:?} but NuGet rejected the settings with {answer}\n{}",
                    describe()
                );
                assert_eq!(
                    model_within_deadline(root.clone(), environment.clone()).as_ref(),
                    Ok(&committed),
                    "removing an item from a section Borzoi skips changed its answer"
                );
                replays.push(harness.oracle.request(&request));
                answer = replays.last().unwrap();
            }
            let theirs = answer;
            let folder = normalise(theirs["folder"].as_str().expect("folder"));
            assert_eq!(
                committed.folder,
                folder,
                "Borzoi and NuGet chose different package folders\n{}",
                describe()
            );
            let files: Vec<PathBuf> = theirs["configFilePaths"]
                .as_array()
                .expect("configFilePaths")
                .iter()
                .map(|path| PathBuf::from(path.as_str().expect("a path")))
                .collect();
            assert_eq!(
                committed.config_files,
                files,
                "Borzoi and NuGet disagree on the config files or their order\n{}",
                describe()
            );
            if answered {
                Verdict::Committed(committed)
            } else {
                Verdict::CommittedAfterRepairs(replays)
            }
        }
        Err(decline) => Verdict::Declined {
            decline,
            nuget_threw: (!answered).then(|| {
                let message = theirs["message"].as_str().unwrap_or("");
                let message: String = message.chars().take(60).collect();
                format!(
                    "{}: {message}",
                    theirs["exceptionType"].as_str().unwrap_or("?")
                )
            }),
        },
    };
    (verdict, user_config)
}

/// Resolve `.` and `..` and drop trailing separators before comparing paths.
fn normalise(path: &str) -> PathBuf {
    let mut out = PathBuf::from("/");
    for component in Path::new(path).components() {
        match component {
            std::path::Component::Normal(name) => out.push(name),
            std::path::Component::ParentDir => {
                out.pop();
            }
            _ => {}
        }
    }
    out
}

// ----------------------------------------------------------------------------
// The generator
// ----------------------------------------------------------------------------

/// The spellings a config file is written under in a folder of the walk: the
/// three NuGet looks for on a case-sensitive volume, and two it never does.
const WALK_SPELLINGS: &[&str] = &[
    "nuget.config",
    "NuGet.config",
    "NuGet.Config",
    "NUGET.CONFIG",
    "nuget.Config",
];

/// Names in the user's additional config folder (and the machine-wide one).
const LISTED_NAMES: &[&str] = &[
    "a.config",
    "b.Config",
    "C.config",
    "_u.config",
    "d.CONFIG",
    "nuget.config",
    "e.config.bak",
    "f.txt",
];

/// The user config under the home `home`, relative to the harness base.
const USER_CONFIG: &str = "home/.nuget/NuGet/NuGet.Config";

/// The directory of additional user config files under `home`.
fn additional_config_folder(home: &str) -> String {
    format!("{home}/.nuget/NuGet/config")
}

/// A plain name: `stem` and `ext`, nothing hostile.
fn plain(stem: &str, ext: &str) -> Rendered {
    Name {
        parts: name::PLAIN,
        twin: None,
    }
    .render(stem, ext)
}

/// Return `NuGet.Config`, the name all supported platforms recognise
/// when it's the only candidate in a directory.
fn default_config_name() -> Rendered {
    plain("NuGet", ".Config")
}

/// Does NuGet read the contents of a file in this state?
fn content_is_read(state: State) -> bool {
    matches!(
        state,
        State::Regular | State::Symlink | State::SymlinkOutOfTree | State::ReadOnly
    )
}

/// Names for directories between the project and the file system root.
/// Use names we can send to NuGet as JSON.
fn walk_folder_names() -> &'static [Entry<Name>] {
    static NAMES: OnceLock<Vec<Entry<Name>>> = OnceLock::new();
    NAMES.get_or_init(|| {
        name::alphabet()
            .filtered(|e| e.value.varies("d", "") && e.value.render("d", "").to_str().is_some())
    })
}

/// Which changes to the environment can we make between requests?
fn request_environments() -> &'static [Entry<env::Variables>] {
    static ENVIRONMENTS: OnceLock<Vec<Entry<env::Variables>>> = OnceLock::new();
    ENVIRONMENTS.get_or_init(|| env::alphabet().filtered(|e| separate_oracle_settings(e).is_none()))
}

/// If this case needs a fresh oracle, return the variables to set for
/// the oracle and for the process it runs in.
#[allow(clippy::type_complexity)]
fn separate_oracle_settings(
    entry: &Entry<env::Variables>,
) -> Option<(
    Vec<(&'static str, &'static str)>,
    Vec<(&'static str, &'static str)>,
)> {
    let fixed: Vec<_> = entry
        .value
        .iter()
        .copied()
        .filter(|(name, _)| PROCESS_VARIABLES.contains(name))
        .collect();
    let process: Vec<_> = if entry.dimension == Dimension::Locale {
        entry.value.to_vec()
    } else {
        Vec::new()
    };
    (!fixed.is_empty() || !process.is_empty()).then_some((fixed, process))
}

fn gen_value(rng: &mut SplitMix64, base: &Path) -> String {
    let absolute = base.join("abs").join(format!("g{}", rng.below(3)));
    let absolute = absolute.to_str().expect("UTF-8");
    let values: [String; 22] = [
        "pkgs".into(),
        "./pkgs".into(),
        "../pkgs".into(),
        "a/../b".into(),
        "pkgs/".into(),
        "deep//er/./pkgs".into(),
        String::new(),
        "%BORZOI_GPF_A%".into(),
        "%BORZOI_GPF_A%/x".into(),
        "%BORZOI_GPF_B%/y".into(),
        "%BORZOI_GPF_UNSET%".into(),
        "%BORZOI_GPF_EMPTY%".into(),
        absolute.to_owned(),
        format!("{absolute}/"),
        format!("{absolute}/../h"),
        " pkgs".into(),
        "pk gs".into(),
        "c:pkgs".into(),
        "pk\\gs".into(),
        "~/pkgs".into(),
        "pkgs#1".into(),
        "%%".into(),
    ];
    // Bias towards values inside the domain.
    if rng.below(3) == 0 {
        rng.pick(&values).clone()
    } else {
        values[rng.below(15)].clone()
    }
}

/// Generate one setting and report whether NuGet rejects it. Record any
/// unusual value we chose in `hostile`.
fn gen_item(
    rng: &mut SplitMix64,
    base: &Path,
    mix: bool,
    hostile: &mut BTreeSet<Dimension>,
) -> (String, bool) {
    let key = *rng.pick(&[
        "globalPackagesFolder",
        "globalPackagesFolder",
        "globalPackagesFolder",
        "GlobalPackagesFolder",
        "GLOBALPACKAGESFOLDER",
        " globalPackagesFolder",
    ]);
    let value = gen_value(rng, base);
    // The generated values hold no markup, so each is its own plain
    // spelling, which a hostile one replaces.
    let drawn = if mix {
        xml::alphabet().sample(rng.next())
    } else {
        None
    };
    let spelt = drawn.and_then(|entry| {
        xml::spell(&value, entry.value, xml::Place::Attribute).map(|s| (entry.dimension, s.xml))
    });
    let (value, spelling) = match spelt {
        Some((dimension, spelt)) => (spelt, Some(dimension)),
        None => (value, None),
    };
    let item = match rng.below(80) {
        20..=21 => format!("<add value=\"{value}\" key=\"{key}\" />"),
        22..=23 => format!("<ADD key=\"{key}\" value=\"{value}\" />"),
        24..=25 => "<add key=\"repositoryPath\" value=\"repo\" />".to_owned(),
        26..=27 => "<clear />".to_owned(),
        28 => "<Clear/>".to_owned(),
        29..=30 => format!("<add key=\"{key}\" value=\"{value}\"></add>"),
        31 => "<!-- a comment -->".to_owned(),
        // Inside the vocabulary NuGet reads, outside the one modelled.
        32..=35 => match rng.below(3) {
            0 => format!("<add key=\"{key}\" value=\"{value}\" extra=\"1\" />"),
            1 => "<remove key=\"x\" />".to_owned(),
            _ => "loose text".to_owned(),
        },
        // NuGet throws: its attribute names are exact, and an `add` needs a
        // key and a value.
        36 => {
            if let Some(dimension) = spelling {
                hostile.insert(dimension);
            }
            return (format!("<add Key=\"{key}\" value=\"{value}\" />"), true);
        }
        37 => return (format!("<add key=\"{key}\" />"), true),
        _ => format!("<add key=\"{key}\" value=\"{value}\" />"),
    };
    // A spelling counts where the item keeps the value it spelt.
    if let Some(dimension) = spelling
        && item.contains(&format!("value=\"{value}\""))
    {
        hostile.insert(dimension);
    }
    (item, false)
}

/// Generate a config file and report whether NuGet would reject a section
/// Borzoi ignores. For example, a `Config` section can hide a later `config`
/// section. Record the unusual spellings we use in `hostile`.
fn gen_config(
    rng: &mut SplitMix64,
    base: &Path,
    mix: bool,
    hostile: &mut BTreeSet<Dimension>,
) -> (Vec<u8>, bool) {
    // The spellings drawn into this file, which count only if the file keeps
    // them: a truncated one may not.
    let mut drawn = BTreeSet::new();
    // At most one fault per file, so most cases are clean enough to commit.
    let fault = if rng.below(16) == 0 {
        1 + rng.below(6)
    } else {
        0
    };
    let declaration = match fault {
        1 => *rng.pick(&[
            "<?xml version=\"1.0\" encoding=\"utf-16\"?>\n",
            "<?xml version=\"1.1\"?>\n",
        ]),
        _ => *rng.pick(&[
            "",
            "",
            "<?xml version=\"1.0\"?>\n",
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n",
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n",
        ]),
    };
    let root = if fault == 2 {
        "settings"
    } else {
        *rng.pick(&[
            "configuration",
            "configuration",
            "configuration",
            "Configuration",
            "CONFIGURATION",
        ])
    };
    let mut body = String::new();
    let mut unread_fault = false;
    let mut config_like = false;
    for _ in 0..rng.below(4) {
        match rng.below(7) {
            0 => body.push_str(
                "<packageSources><clear /><add key=\"local\" value=\"/nonexistent/feed\" /></packageSources>",
            ),
            1 => {
                let (item, throws) = gen_item(rng, base, mix, &mut drawn);
                unread_fault |= throws;
                config_like = true;
                body.push_str(&format!("<Config>{item}</Config>"));
            }
            _ => {
                body.push_str("<config>");
                for _ in 0..rng.below(5) {
                    let (item, throws) = gen_item(rng, base, mix, &mut drawn);
                    unread_fault |= throws && config_like;
                    body.push_str(&item);
                }
                body.push_str("</config>");
                config_like = true;
            }
        }
    }
    match fault {
        3 => body.push_str("<config foo=\"1\" /><config />"),
        4 => body.push_str("<x:config xmlns:x=\"urn:x\" />"),
        _ => {}
    }
    let mut text = format!("{declaration}<{root}>{body}</{root}>\n");
    if fault == 5 {
        let cut = rng.below(text.len());
        text.truncate(cut);
    } else {
        hostile.extend(drawn);
    }
    let mut bytes = Vec::new();
    if rng.below(6) == 0 {
        bytes.extend_from_slice(b"\xEF\xBB\xBF");
    }
    bytes.extend_from_slice(text.as_bytes());
    if fault == 6 {
        // Not UTF-8.
        bytes.push(0xff);
    }
    (bytes, unread_fault)
}

fn gen_case(rng: &mut SplitMix64, base: &Path, cli_home: bool) -> Case {
    // One case in `RATE` mixes hostile values in, each of its draws then
    // hostile at `RATE` again: drawn at every site of every case, nearly no
    // case would be the generator's own.
    let mix = rng.next().is_multiple_of(hostile::RATE);
    let draw = |rng: &mut SplitMix64| if mix { rng.next() } else { 1 };
    let mut hostile = BTreeSet::new();
    let mut placements = Vec::new();
    let mut unanswerable = None;
    let depth = rng.below(4);
    let mut folders = vec!["tree".to_owned()];
    for level in 0..=depth {
        let parent = folders.last().expect("a folder").clone();
        let component = match hostile::sample(walk_folder_names(), draw(rng)) {
            Some(entry) => {
                let rendered = entry.value.render("d", "");
                let text = rendered
                    .to_str()
                    .expect("a walk folder's name is text")
                    .to_owned();
                hostile.insert(entry.dimension);
                placements.push(Placement {
                    dir: parent.clone(),
                    name: rendered,
                    state: State::Directory,
                    content: Vec::new(),
                });
                text
            }
            None => format!("l{level}"),
        };
        folders.push(format!("{parent}/{component}"));
    }
    let root = folders.last().expect("a folder").clone();
    let mut files = Vec::new();
    let mut unread_fault = false;
    for folder in &folders {
        if rng.below(5) < 2 {
            if let Some(entry) = hostile::fs::alphabet().sample(draw(rng)) {
                // The folder's only file, under the spelling NuGet opens.
                let mut spellings = BTreeSet::new();
                let (bytes, fault) = gen_config(rng, base, mix, &mut spellings);
                if content_is_read(entry.value) {
                    unread_fault |= fault;
                    hostile.extend(spellings);
                }
                hostile.insert(entry.dimension);
                if entry.value == State::Fifo {
                    unanswerable = Some(OPENS_A_FIFO);
                }
                placements.push(Placement {
                    dir: folder.clone(),
                    name: default_config_name(),
                    state: entry.value,
                    content: bytes,
                });
                continue;
            }
            let spelling = rng.pick(WALK_SPELLINGS);
            // Two spellings in one folder may be one file (the same pick, or
            // a volume that ignores case), the second written over the
            // first: neither then holds a hostile spelling, which the census
            // would count for bytes no reader saw.
            let two = rng.below(10) == 0;
            let (bytes, fault) = gen_config(rng, base, mix && !two, &mut hostile);
            unread_fault |= fault;
            files.push((format!("{folder}/{spelling}"), bytes));
            if two {
                let other = rng.pick(WALK_SPELLINGS);
                let (bytes, fault) = gen_config(rng, base, false, &mut hostile);
                unread_fault |= fault;
                files.push((format!("{folder}/{other}"), bytes));
            }
        }
    }
    let home = if cli_home { "cli-home" } else { "home" };
    // Mostly present: the model declines where there is no user config,
    // which NuGet would write.
    if rng.below(8) != 0 {
        // Mostly the spelling NuGet loads on every platform: on Linux the
        // other is no user config.
        let spelling = if rng.below(16) == 0 {
            "nuget.config"
        } else {
            "NuGet.Config"
        };
        let state = hostile::fs::alphabet().sample(draw(rng));
        let mut spellings = BTreeSet::new();
        let (bytes, fault) = gen_config(rng, base, mix, &mut spellings);
        match state {
            Some(entry) => {
                if content_is_read(entry.value) {
                    unread_fault |= fault;
                    hostile.extend(spellings);
                }
                hostile.insert(entry.dimension);
                if entry.value == State::Fifo {
                    unanswerable = Some(OPENS_A_FIFO);
                }
                placements.push(Placement {
                    dir: format!("{home}/.nuget/NuGet"),
                    name: default_config_name(),
                    state: entry.value,
                    content: bytes,
                });
            }
            None => {
                unread_fault |= fault;
                hostile.extend(spellings);
                files.push((format!("{home}/.nuget/NuGet/{spelling}"), bytes));
            }
        }
    }
    // `read` is whether NuGet lists the folder at all on this platform. Of
    // its files NuGet loads those named `.config` in any case; the content of
    // another is read by no one, so its spellings are no draw and a fault in
    // it explains nothing NuGet throws.
    let mut listed =
        |folder: &str, read: bool, rng: &mut SplitMix64, hostile: &mut BTreeSet<Dimension>| {
            let loaded = |name: &[u8]| read && name.to_ascii_lowercase().ends_with(b".config");
            let mut names = BTreeSet::new();
            // At most one hostile name per folder: two may be one file to a file
            // system that folds case.
            let mut hostile_name = None;
            for _ in 0..=rng.below(3) {
                match name::alphabet().sample(draw(rng)) {
                    Some(entry) if hostile_name.is_none() && entry.value.varies("a", ".config") => {
                        hostile_name = Some((entry.dimension, entry.value.render("a", ".config")));
                    }
                    _ => {
                        names.insert(*rng.pick(LISTED_NAMES));
                    }
                }
            }
            for name in names {
                let mut spellings = BTreeSet::new();
                let (bytes, fault) = gen_config(rng, base, mix, &mut spellings);
                if loaded(name.as_bytes()) {
                    unread_fault |= fault;
                    hostile.extend(spellings);
                }
                files.push((format!("{folder}/{name}"), bytes));
            }
            if let Some((dimension, name)) = hostile_name {
                // Its content holds no hostile spelling: on a volume that ignores
                // case a listed name written after it may be the same file.
                let (bytes, fault) = gen_config(rng, base, false, &mut BTreeSet::new());
                unread_fault |= fault && loaded(name.bytes());
                hostile.insert(dimension);
                placements.push(Placement {
                    dir: folder.to_owned(),
                    name,
                    state: State::Regular,
                    content: bytes,
                });
            }
        };
    if rng.below(4) == 0 {
        listed(&additional_config_folder(home), true, rng, &mut hostile);
    }
    if rng.below(5) == 0 {
        // The machine-wide folder is here on Linux alone.
        listed(
            "common/NuGet/Config",
            cfg!(target_os = "linux"),
            rng,
            &mut hostile,
        );
    }
    let absolute = base.join("env-abs");
    let absolute = absolute.to_str().expect("UTF-8").to_owned();
    let nuget_packages = match rng.below(8) {
        0 => Some(absolute.clone() + "/np"),
        1 => Some(String::new()),
        2 => Some("relative/np".to_owned()),
        _ => None,
    };
    let a = match rng.below(4) {
        0 => None,
        1 => Some("rel/a".to_owned()),
        2 => Some(String::new()),
        _ => Some(absolute + "/a"),
    };
    let mut made = Vec::new();
    if rng.below(8) != 0 {
        made.push("home");
    }
    if rng.below(2) == 0 {
        made.push("cli-home");
    }
    let mut case = Case {
        files,
        unread_fault,
        folders: made,
        variables: vec![
            ("NUGET_PACKAGES", nuget_packages),
            ("BORZOI_GPF_A", a),
            ("BORZOI_GPF_B", Some("sub".to_owned())),
            ("BORZOI_GPF_EMPTY", Some(String::new())),
        ],
        root,
        placements,
        hostile,
        unanswerable,
        user_config: format!("{home}/.nuget/NuGet/NuGet.Config"),
    };
    if let Some(entry) = hostile::sample(request_environments(), draw(rng)) {
        case.hostile.insert(entry.dimension);
        for (name, value) in entry.value {
            case.set_variable(name, Some((*value).to_owned()));
        }
    }
    case
}

/// A config file whose `config` section sets the folder to `value` (written
/// as it is), with `between` around its item.
fn config_text(value: &str, between: &str) -> Vec<u8> {
    format!(
        "<configuration><config>{between}<add key=\"globalPackagesFolder\" value=\"{value}\" />\
         {between}</config></configuration>\n"
    )
    .into_bytes()
}

/// Where [`cover`] puts a hostile state: each place NuGet opens a config file.
#[derive(Debug, Clone, Copy)]
enum Where {
    /// The only file of a folder of the walk.
    Walk,
    /// The user config.
    User,
    /// A file in the user's additional config folder.
    Listed,
}

/// Try each unusual input at least once. Test each file system state
/// wherever NuGet can open a settings file, then vary file names, XML
/// and environment variables.
fn cover(census: &Census) {
    let mut harness = Harness::spawn(false);
    let mut tally = Tally::default();
    let one = |dimension: Dimension| BTreeSet::from([dimension]);

    for entry in hostile::fs::alphabet().entries() {
        for place in [Where::Walk, Where::User, Where::Listed] {
            let (dir, name) = match place {
                Where::Walk => ("tree/l0".to_owned(), default_config_name()),
                Where::User => ("home/.nuget/NuGet".to_owned(), default_config_name()),
                Where::Listed => (additional_config_folder("home"), plain("a", ".config")),
            };
            let mut case = Case {
                placements: vec![Placement {
                    dir,
                    name,
                    state: entry.value,
                    content: config_text("hostile-state", ""),
                }],
                hostile: one(entry.dimension),
                unanswerable: (entry.value == State::Fifo).then_some(OPENS_A_FIFO),
                ..Case::empty()
            };
            if matches!(place, Where::User) {
                case.files.clear();
            }
            run_case(&mut harness, census, &mut tally, &case);
        }
    }

    for entry in name::alphabet().entries() {
        // As a file in the folder NuGet lists, beside its twin where the file
        // system holds the two apart.
        if entry.value.varies("a", ".config") {
            let rendered = entry.value.render("a", ".config");
            let mut placements = vec![Placement {
                dir: additional_config_folder("home"),
                name: rendered.clone(),
                state: State::Regular,
                content: config_text("named", ""),
            }];
            let twin = entry.value.twin("a", ".config").filter(|twin| {
                match harness.hostile.holds_apart(&rendered, twin) {
                    Ok(()) => true,
                    Err(refusal) => {
                        census.unmakeable(&refusal);
                        false
                    }
                }
            });
            if let Some(twin) = twin {
                placements.push(Placement {
                    dir: additional_config_folder("home"),
                    name: twin,
                    state: State::Regular,
                    content: config_text("twin", ""),
                });
            }
            let case = Case {
                placements,
                hostile: one(entry.dimension),
                ..Case::empty()
            };
            run_case(&mut harness, census, &mut tally, &case);
        }
        // As a folder of the walk, holding the config file whose relative
        // value resolves under it.
        let rendered = entry.value.render("d", "");
        if let Some(text) = rendered.to_str().filter(|_| entry.value.varies("d", "")) {
            let mut case = Case {
                root: format!("tree/{text}/l1"),
                placements: vec![Placement {
                    dir: "tree".to_owned(),
                    name: rendered.clone(),
                    state: State::Directory,
                    content: Vec::new(),
                }],
                hostile: one(entry.dimension),
                ..Case::empty()
            };
            case.files
                .push((format!("tree/{text}/NuGet.Config"), config_text("pkgs", "")));
            run_case(&mut harness, census, &mut tally, &case);
        }
    }

    for entry in xml::alphabet().entries() {
        // The value, in its attribute; and the whitespace between the items,
        // which only an element's content can spell as a section or around a
        // comment.
        let value = xml::spell("p\tkgs", entry.value, xml::Place::Attribute)
            .map(|spelt| config_text(&spelt.xml, ""));
        let between = xml::spell("\n\t", entry.value, xml::Place::Element)
            .map(|spelt| config_text("pkgs", &spelt.xml));
        for bytes in [value, between].into_iter().flatten() {
            let case = Case {
                files: vec![(USER_CONFIG.to_owned(), bytes)],
                hostile: one(entry.dimension),
                ..Case::empty()
            };
            run_case(&mut harness, census, &mut tally, &case);
        }
    }

    for entry in env::alphabet().entries() {
        // A config value naming the first variable, so its value is read
        // however little NuGet makes of the variable itself.
        let (first, _) = entry.value[0];
        let mut case = Case {
            hostile: one(entry.dimension),
            ..Case::empty()
        };
        case.files.push((
            "tree/l0/NuGet.Config".to_owned(),
            config_text(&format!("%{first}%/sub"), ""),
        ));
        match separate_oracle_settings(entry) {
            None => {
                for (name, value) in entry.value {
                    case.set_variable(name, Some((*value).to_owned()));
                }
                run_case(&mut harness, census, &mut tally, &case);
            }
            Some((fixed, process)) => {
                // A hostile home is a path outside the test's tree: NuGet
                // would write its user config there (or, given a home it
                // cannot read, under the oracle's working folder), and the
                // test owns neither. The path is nowhere, so there is no
                // user config there for the model to read.
                for (name, value) in &fixed {
                    if matches!(*name, "HOME" | "DOTNET_CLI_HOME") {
                        assert!(
                            !Path::new(value).exists(),
                            "{value}, which the hostile environments name as nowhere, exists"
                        );
                        case.unanswerable = Some(
                            "NuGet's home is outside the test's tree, where the test owns \
                             nothing NuGet writes",
                        );
                    }
                }
                let mut own = Harness::spawn_with(false, &fixed, &process);
                run_case(&mut own, census, &mut tally, &case);
            }
        }
    }
    eprintln!("settings_diff cover: {tally:#?}");
}

/// Counts for the report and for checking that each sweep covered the
/// expected cases.
#[derive(Default, Debug)]
struct Tally {
    cases: usize,
    /// Ordinary cases with a user config. Use this count to check how often
    /// Borzoi answers when we haven't deliberately supplied unusual inputs.
    plain_cases: usize,
    plain_committed: usize,
    environment: usize,
    config: usize,
    config_relative: usize,
    config_expanded: usize,
    config_beyond_first: usize,
    default: usize,
    many_files: usize,
    declined_nuget_threw: usize,
    declined_unanswerable: usize,
    unread_faults: usize,
    unmade: usize,
    nuget_threw: BTreeMap<String, usize>,
    declined_nuget_answered: BTreeMap<String, usize>,
}

/// Compare one case and record its outcome and the inputs it exercised.
fn run_case(harness: &mut Harness, census: &Census, tally: &mut Tally, case: &Case) {
    let (verdict, user_config) = grade(harness, case);
    let outcome = match &verdict {
        Verdict::Unmade(refusal) => {
            tally.unmade += 1;
            census.unmakeable(refusal);
            return;
        }
        Verdict::Committed(_) => "commit",
        Verdict::CommittedAfterRepairs(_) => "commit where NuGet threw elsewhere",
        Verdict::Declined {
            nuget_threw: None, ..
        } => "decline",
        Verdict::Declined {
            nuget_threw: Some(_),
            ..
        } => "decline where NuGet threw",
        Verdict::DeclinedUnanswerable => "decline where NuGet has no answer",
    };
    census.reached(&case.hostile, outcome);
    tally.cases += 1;
    if case.hostile.is_empty() {
        tally.plain_cases += usize::from(user_config);
        tally.plain_committed += usize::from(matches!(verdict, Verdict::Committed(_)));
    }
    match verdict {
        Verdict::Committed(committed) => {
            if committed.config_files.len() >= 3 {
                tally.many_files += 1;
            }
            match &committed.origin {
                FolderOrigin::Environment => tally.environment += 1,
                FolderOrigin::Default => tally.default += 1,
                FolderOrigin::Config { file } => {
                    tally.config += 1;
                    if !committed.folder.starts_with(harness.base.join("abs"))
                        && !committed.folder.starts_with(harness.base.join("env-abs"))
                    {
                        tally.config_relative += 1;
                    }
                    if committed.folder.starts_with(harness.base.join("env-abs"))
                        || committed.folder.ends_with("sub/y")
                    {
                        tally.config_expanded += 1;
                    }
                    if Some(file) != committed.config_files.first() {
                        tally.config_beyond_first += 1;
                    }
                }
            }
        }
        Verdict::CommittedAfterRepairs(_) => tally.unread_faults += 1,
        Verdict::DeclinedUnanswerable => tally.declined_unanswerable += 1,
        Verdict::Unmade(_) => unreachable!("returned above"),
        Verdict::Declined {
            decline,
            nuget_threw,
        } => match nuget_threw {
            None => {
                let kind = match &decline {
                    GlobalPackagesFolderDecline::ConfigFile { decline, .. } => {
                        let reason = decline.to_string();
                        format!(
                            "ConfigFile: {}",
                            reason.chars().take(50).collect::<String>()
                        )
                    }
                    other => {
                        let kind = format!("{other:?}");
                        kind.split([' ', '{', '(']).next().unwrap_or("").to_owned()
                    }
                };
                *tally.declined_nuget_answered.entry(kind).or_default() += 1;
            }
            Some(threw) => {
                tally.declined_nuget_threw += 1;
                *tally.nuget_threw.entry(threw).or_default() += 1;
            }
        },
    }
}

fn sweep(census: &Census, seed: u64, cases: usize, cli_home: bool) -> Tally {
    let mut harness = Harness::spawn(cli_home);
    let mut rng = SplitMix64(seed);
    let mut tally = Tally::default();
    for _ in 0..cases {
        let case = gen_case(&mut rng, &harness.base.clone(), cli_home);
        run_case(&mut harness, census, &mut tally, &case);
    }
    eprintln!("settings_diff tally (seed {seed}, cli_home {cli_home}): {tally:#?}");
    tally
}

/// Use the requested number of cases for each seed or the test's default.
fn cases_per_seed(default: usize) -> usize {
    std::env::var("BORZOI_SETTINGS_CASES")
        .ok()
        .and_then(|cases| cases.parse().ok())
        .unwrap_or(default)
}

/// Require an answer for at least a third of ordinary cases with a user
/// config, plus at least one example of each way to select a folder and
/// at least one refusal where NuGet threw an exception.
fn assert_floors(tally: &Tally) {
    assert!(
        tally.plain_committed * 3 >= tally.plain_cases,
        "Borzoi answered fewer than one third of ordinary cases with a user config: {tally:#?}"
    );
    for (what, count) in [
        ("from NUGET_PACKAGES", tally.environment),
        ("from a config file", tally.config),
        ("from a relative value", tally.config_relative),
        ("from an expanded value", tally.config_expanded),
        (
            "from a file other than the most significant",
            tally.config_beyond_first,
        ),
        ("from the default", tally.default),
        ("over three or more config files", tally.many_files),
        ("where NuGet threw", tally.declined_nuget_threw),
    ] {
        assert!(
            count > 0,
            "no test case covered a result {what}: {tally:#?}"
        );
    }
}

/// Run the fixed cases and each random sample. Check coverage for each
/// sample and the set of unusual inputs across the entire run.
fn run(sweeps: &[(u64, usize, bool)]) {
    let census = hostile::coverage::open(file!(), CENSUS, &[]);
    cover(&census);
    for &(seed, cases, cli_home) in sweeps {
        assert_floors(&sweep(&census, seed, cases, cli_home));
    }
    census.finish(REGENERATE);
}

#[test]
fn global_packages_folder_matches_nuget() {
    run(&[
        (0x5e77_1465, cases_per_seed(300), false),
        (0xc11_4093, cases_per_seed(150), true),
    ]);
}

#[test]
#[ignore = "deep sweep; run with --ignored"]
fn deep_global_packages_folder_matches_nuget() {
    run(&[
        (1, cases_per_seed(3000), false),
        (2, cases_per_seed(3000), true),
        (3, cases_per_seed(3000), false),
    ]);
}

#[test]
fn an_unopened_config_cannot_excuse_a_relative_packages_folder() {
    let mut harness = Harness::spawn(false);
    let mut case = Case::empty();
    case.set_variable("NUGET_PACKAGES", Some("relative".to_owned()));
    case.files.push((
        "tree/l0/ignored.xml".to_owned(),
        b"<configuration><Config><add key='bad'/></Config></configuration>".to_vec(),
    ));
    case.unread_fault = true;
    assert!(matches!(
        grade(&mut harness, &case).0,
        Verdict::Declined { .. }
    ));
    let answer = harness.oracle.request(&json!({
        "op": "globalPackagesFolder",
        "root": harness.base.join(&case.root),
        "environment": case.variables,
    }));
    assert_eq!(answer["stage"], "folder", "{answer}");
}

fn two_unread_faults() -> Case {
    let mut case = Case::empty();
    case.files[0].1 = b"<configuration>
        <Config><add Key='bad' value='x'/></Config>
        <config><add key='bad'/></config>
    </configuration>"
        .to_vec();
    case.unread_fault = true;
    case
}

#[test]
fn multiple_unread_faults_need_a_successful_replay() {
    // Exercise a non-default hierarchy. Grade compares the exact folder
    // and file list, which can also include machine-wide settings.
    let mut case = two_unread_faults();
    case.files.push((
        format!("{}/extra.config", additional_config_folder("home")),
        config_text("custom-packages", ""),
    ));
    for locale in [None, Some("fr_FR.UTF-8"), Some("tr_TR.UTF-8")] {
        let mut harness = match locale {
            None => Harness::spawn(false),
            Some(locale) => Harness::spawn_with(false, &[], &[("LC_ALL", locale)]),
        };
        let (verdict, _) = grade(&mut harness, &case);
        let Verdict::CommittedAfterRepairs(replays) = verdict else {
            panic!("locale {locale:?}, expected a replay, got {verdict:?}");
        };
        let [remaining, success] = replays.as_slice() else {
            panic!("locale {locale:?}, expected two replays, got {replays:?}");
        };
        assert_eq!(remaining["ok"], false);
        assert_eq!(remaining["stage"], "settings");
        assert!(
            remaining["message"]
                .as_str()
                .unwrap()
                .contains("Missing required attribute 'value'"),
            "{remaining}"
        );
        assert_eq!(success["ok"], true, "{success}");
    }
}

#[test]
fn repairing_unread_items_cannot_excuse_a_subsequent_folder_error() {
    let mut harness = Harness::spawn(false);
    let mut case = two_unread_faults();
    case.set_variable("NUGET_PACKAGES", Some("relative".to_owned()));
    lay_out(&mut harness, &case).unwrap();
    let request = json!({
        "op": "globalPackagesFolder",
        "root": harness.base.join(&case.root),
        "environment": case.variables,
    });
    let files = [harness.base.join(&case.user_config)];
    for _ in 0..2 {
        let answer = harness.oracle.request(&request);
        assert!(!repair_unread_item(&mut harness, &mut case, &[], &answer));
        assert!(
            repair_unread_item(&mut harness, &mut case, &files, &answer),
            "{answer}"
        );
    }
    let answer = harness.oracle.request(&request);
    assert_eq!(answer["stage"], "folder", "{answer}");
    assert!(!repair_unread_item(
        &mut harness,
        &mut case,
        &files,
        &answer
    ));
}
