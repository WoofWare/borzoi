//! Check how we resolve the workload locator SDKs after we damage a copy of
//! the .NET installation that contains SDKs 8 and 10.
//!
//! `workload_locator_diff` invents its layouts. This differential starts from
//! what the SDKs ship: it copies what the resolver reads of the devshell's root
//! of SDK 8 and SDK 10 (`BORZOI_DOTNET_ROOT_SDK8`), whose stock workload set
//! ends in a comma (#1134), changes one or two of the things read there, and
//! holds what we answer for each SDK in it to that SDK's own resolver, on its own
//! runtime.
#![cfg(unix)]

use std::path::{Path, PathBuf};

use borzoi_msbuild::SdkResolution;
use borzoi_msbuild::observed::host_fs::HostPath as _;
use borzoi_msbuild::observed::{Observer, host_fs};
use borzoi_msbuild::workloads::{
    ProcessArchitecture, WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR, WORKLOAD_MANIFEST_TARGETS_LOCATOR,
    WorkloadEnvironment, resolve_workload_locator,
};
use borzoi_oracle_harness::workload_oracle::Oracle;
use serde_json::json;

use crate::common::SplitMix64;
use crate::workload_locator_diff::{
    RID_CHAIN, SDK8_ROOT_VAR, name_of, process_architecture, sdk8_root_sdks, subdirectories, write,
};

/// A copy of what the resolver reads of the SDK 8 root: its manifests, sets and
/// markers, and the known list and runtime identifiers of each SDK.
struct StockRoot {
    _dir: tempfile::TempDir,
    dotnet_root: PathBuf,
    user_root: PathBuf,
    global_json: Option<String>,
    description: String,
}

/// Every file below `dir`, through links, by its path from there.
fn files_below(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(at) = pending.pop() {
        let Ok(entries) = host_fs::read_dir(dir.join(&at)) else {
            continue;
        };
        for entry in entries {
            let below = at.join(entry.expect("a directory entry").file_name());
            if dir.join(&below).host_is_dir() {
                pending.push(below);
            } else {
                found.push(below);
            }
        }
    }
    found.sort();
    found
}

impl StockRoot {
    /// The SDK 8 root as it is, with `sdks` as its SDKs, each given SDK 8's
    /// files where the root holds none of that name.
    fn copy(sdks: &[&str]) -> StockRoot {
        let real = PathBuf::from(std::env::var_os(SDK8_ROOT_VAR).unwrap());
        let sdk8 = sdk8_root_sdks()
            .into_iter()
            .find(|sdk| name_of(sdk).starts_with("8."))
            .unwrap();
        let dir = tempfile::TempDir::new().unwrap();
        let root = host_fs::canonicalize(dir.path()).unwrap();
        let dotnet_root = root.join("dotnet");
        for tree in ["sdk-manifests", "metadata"] {
            for file in files_below(&real.join(tree)) {
                let bytes = host_fs::read(real.join(tree).join(&file)).unwrap();
                let to = dotnet_root.join(tree).join(&file);
                std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                std::fs::write(to, bytes).unwrap();
            }
        }
        for sdk in sdks {
            let own = real.join("sdk").join(sdk);
            let from = if own.host_is_dir() { own } else { sdk8.clone() };
            for name in [RID_CHAIN, "KnownWorkloadManifests.txt"] {
                write(
                    &dotnet_root.join("sdk").join(sdk).join(name),
                    &host_fs::read_to_string(from.join(name)).unwrap(),
                );
            }
        }
        let user_root = root.join("user");
        std::fs::create_dir_all(&user_root).unwrap();
        StockRoot {
            _dir: dir,
            dotnet_root,
            user_root,
            global_json: None,
            description: String::new(),
        }
    }

    fn baseline_band(&self) -> PathBuf {
        self.dotnet_root.join("sdk-manifests/8.0.100")
    }

    /// The stock set's folder.
    fn stock_folder(&self) -> PathBuf {
        let sets = subdirectories(&self.baseline_band().join("workloadsets"));
        sets.into_iter()
            .find(|set| name_of(set).contains("-baseline.") && name_of(set) != DECOY_SET)
            .expect("the root holds a stock set")
    }

    fn stock_file(&self) -> PathBuf {
        self.stock_folder().join("baseline.workloadset.json")
    }

    /// What we answer `locator` for the SDK `host`.
    fn ours(&self, host: &str, locator: &str) -> Option<Vec<String>> {
        let global_json = match &self.global_json {
            None => Default::default(),
            Some(text) => borzoi_msbuild::parse_global_json(text).unwrap().workloads,
        };
        let env = WorkloadEnvironment {
            user_dotnet_root: Some(&self.user_root),
            overrides_present: false,
            global_json,
            process_architecture: ProcessArchitecture::from_name(process_architecture()),
        };
        let sdk_dir = self.dotnet_root.join("sdk").join(host);
        match resolve_workload_locator(locator, &sdk_dir, &env, &Observer::new()) {
            Ok(SdkResolution::Roots(roots)) => Some(
                roots
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
            ),
            Ok(other) => panic!("a locator resolves to roots, not {other:?}"),
            Err(_) => None,
        }
    }

    /// What the resolver of the SDK `host`, which `oracle` runs, answers.
    fn theirs(&self, oracle: &mut Oracle, host: &str, locator: &str) -> serde_json::Value {
        let global_json = self.global_json.as_ref().map(|text| {
            let path = self.dotnet_root.with_file_name("global.json");
            write(&path, text);
            path
        });
        oracle.request(&json!({
            "op": "resolve",
            "sdk": locator,
            "dotnetRoot": self.dotnet_root.to_string_lossy(),
            "sdkVersion": host,
            "userProfileDir": self.user_root.to_string_lossy(),
            "globalJsonPath": global_json.map(|path| path.to_string_lossy().into_owned()),
        }))
    }
}

/// A second folder named as a stock set's is, which a perturbation adds.
const DECOY_SET: &str = "8.0.413-baseline.1.1";

/// What a perturbation leaves of the claim.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leaves {
    /// The stock set as it was, and nothing in our way: we must answer wherever
    /// the resolver does.
    Ours,
    /// The stock set's file with its comma, and something we need not answer
    /// beside it.
    Stock,
    /// The stock set's file changed or gone, so nothing is owed.
    Changed,
}

/// A part of the root a perturbation writes. Two that share one are not paired:
/// the later could undo or replace what the earlier did, and the pair would be
/// graded as something it is not.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    KnownLists,
    Manifests,
    Sdk8Sets,
    Sdk10Sets,
    /// The baseline band's set folders but the stock one.
    BesideStock,
    StockSet,
    InstallState,
    GlobalJson,
}

type Perturbation = (
    &'static str,
    &'static [Part],
    Leaves,
    fn(&mut StockRoot, &mut SplitMix64),
);

/// The changes a file the resolver reads can hold, each on the real root.
const PERTURBATIONS: &[Perturbation] = &[
    ("nothing", &[], Leaves::Ours, |_, _| {}),
    (
        "no known lists",
        &[Part::KnownLists],
        Leaves::Ours,
        |root, _| {
            for sdk in subdirectories(&root.dotnet_root.join("sdk")) {
                std::fs::remove_file(sdk.join("KnownWorkloadManifests.txt")).unwrap();
            }
        },
    ),
    (
        "an older version of a manifest beside it",
        &[Part::Manifests],
        Leaves::Ours,
        |root, rng| {
            add_version(root, rng, "1.0.0");
        },
    ),
    (
        "a newer version of a manifest beside it",
        &[Part::Manifests],
        Leaves::Ours,
        |root, rng| {
            add_version(root, rng, "99.0.0-rc.1.2");
        },
    ),
    (
        "a four-part version beside it",
        &[Part::Manifests],
        Leaves::Stock,
        |root, rng| {
            add_version(root, rng, "99.0.0.1");
        },
    ),
    (
        "numeric prereleases beside it",
        &[Part::Manifests],
        Leaves::Stock,
        |root, rng| {
            let id = add_version(root, rng, "99.0.0-9");
            copy_version(&id, "99.0.0-9", "99.0.0-10");
        },
    ),
    (
        "an empty prerelease beside it",
        &[Part::Manifests],
        Leaves::Stock,
        |root, rng| {
            let id = add_version(root, rng, "99.0.0");
            copy_version(&id, "99.0.0", "99.0.0-");
        },
    ),
    (
        "a manifest beside no version",
        &[Part::Manifests],
        Leaves::Ours,
        |root, rng| {
            let id = pick_id(root, rng);
            let version = subdirectories(&id).remove(0);
            for file in ["WorkloadManifest.json", "WorkloadManifest.targets"] {
                if version.join(file).host_is_file() {
                    std::fs::rename(version.join(file), id.join(file)).unwrap();
                }
            }
        },
    ),
    (
        "a manifest without targets",
        &[Part::Manifests],
        Leaves::Ours,
        |root, rng| {
            let version = subdirectories(&pick_id(root, rng)).remove(0);
            let _ = std::fs::remove_file(version.join("WorkloadManifest.targets"));
        },
    ),
    (
        "a comment line in a manifest",
        &[Part::Manifests],
        Leaves::Stock,
        |root, rng| {
            edit_manifest(root, rng, |text| {
                text.replacen('{', "{\n  // a comment\n", 1)
            });
        },
    ),
    (
        "a comment after a value in a manifest",
        &[Part::Manifests],
        Leaves::Stock,
        |root, rng| {
            edit_manifest(root, rng, |text| format!("{text} // after"));
        },
    ),
    (
        "a comment before a colon in a manifest",
        &[Part::Manifests],
        Leaves::Stock,
        |root, rng| {
            edit_manifest(root, rng, |text| {
                text.replacen("\"version\"", "\"version\" /* c */", 1)
            });
        },
    ),
    (
        "a comment line outside ASCII",
        &[Part::Manifests],
        Leaves::Stock,
        |root, rng| {
            edit_manifest(root, rng, |text| {
                text.replacen('{', "{\n// \u{e9} \u{2028}\n", 1)
            });
        },
    ),
    (
        "a manifest that is not JSON",
        &[Part::Manifests],
        Leaves::Stock,
        |root, rng| {
            edit_manifest(root, rng, |_| "{".to_owned());
        },
    ),
    (
        "a set of SDK 10's band",
        &[Part::Sdk10Sets, Part::Manifests],
        Leaves::Stock,
        |root, _| {
            add_set(root, "10.0.400", "10.0.401");
            add_set(root, "10.0.100", "10.0.112");
        },
    ),
    (
        "a set of SDK 8's band",
        &[Part::Sdk8Sets, Part::Manifests],
        Leaves::Stock,
        |root, _| {
            add_set(root, "8.0.400", "8.0.425");
        },
    ),
    (
        "an empty sets folder of SDK 8's band",
        &[Part::Sdk8Sets],
        Leaves::Stock,
        |root, _| {
            std::fs::create_dir_all(root.dotnet_root.join("sdk-manifests/8.0.400/workloadsets"))
                .unwrap();
        },
    ),
    (
        "a plain set beside the stock one",
        &[Part::BesideStock, Part::Manifests],
        Leaves::Stock,
        |root, _| {
            add_set(root, "8.0.100", "8.0.100");
        },
    ),
    (
        "an empty set folder beside the stock one",
        &[Part::BesideStock],
        Leaves::Stock,
        |root, _| {
            std::fs::create_dir_all(root.baseline_band().join("workloadsets/8.0.426")).unwrap();
        },
    ),
    (
        "a set file named in capitals beside the stock one",
        &[Part::BesideStock],
        Leaves::Stock,
        |root, _| {
            write(
                &root
                    .baseline_band()
                    .join("workloadsets")
                    .join(DECOY_SET)
                    .join("baseline.WorkloadSet.json"),
                "{}",
            );
        },
    ),
    (
        "the install state, by architecture",
        &[Part::InstallState, Part::Manifests],
        Leaves::Stock,
        |root, rng| {
            install_state(root, rng, process_architecture());
        },
    ),
    (
        "the install state, by no architecture",
        &[Part::InstallState, Part::Manifests],
        Leaves::Stock,
        |root, rng| {
            install_state(root, rng, "");
        },
    ),
    (
        "the install state of another architecture",
        &[Part::InstallState, Part::Manifests],
        Leaves::Stock,
        |root, rng| {
            install_state(root, rng, "S390x");
        },
    ),
    (
        "a global.json that says nothing of sets",
        &[Part::GlobalJson],
        Leaves::Ours,
        |root, _| {
            root.global_json =
                Some(r#"{"sdk": {"version": "8.0.100", "rollForward": "latestMajor"}}"#.to_owned());
        },
    ),
    (
        "a global.json that names the stock set",
        &[Part::GlobalJson, Part::StockSet],
        Leaves::Stock,
        |root, _| {
            let folder = root.stock_folder();
            root.global_json = Some(format!(
                r#"{{"sdk": {{"workloadVersion": "{}"}}}}"#,
                name_of(&folder)
            ));
        },
    ),
    (
        "a global.json that asks for sets",
        &[Part::GlobalJson],
        Leaves::Stock,
        |root, _| {
            root.global_json =
                Some(r#"{"sdk": {"workloads-update-mode": "workload-set"}}"#.to_owned());
        },
    ),
    (
        "a global.json that asks for manifests",
        &[Part::GlobalJson],
        Leaves::Stock,
        |root, _| {
            root.global_json =
                Some(r#"{"sdk": {"workloads-update-mode": "manifests"}}"#.to_owned());
        },
    ),
    (
        "the stock set without its comma",
        &[Part::StockSet],
        Leaves::Changed,
        |root, _| {
            edit_stock(root, |text| text.replace(",\n}", "\n}"));
        },
    ),
    (
        "two commas in the stock set",
        &[Part::StockSet],
        Leaves::Changed,
        |root, _| {
            edit_stock(root, |text| text.replace(",\n}", ",,\n}"));
        },
    ),
    (
        "a comment in the stock set",
        &[Part::StockSet],
        Leaves::Changed,
        |root, _| {
            edit_stock(root, |text| text.replacen('{', "{\n// c", 1));
        },
    ),
    (
        "an id of one dot in the stock set",
        &[Part::StockSet],
        Leaves::Changed,
        |root, _| {
            edit_stock(root, |text| {
                text.replacen("{\n", "{\n\".\": \"1.0.0/8.0.100\",\n", 1)
            });
        },
    ),
    (
        "an id of one dot in SDK 10's own set",
        &[Part::Sdk10Sets],
        Leaves::Stock,
        |root, _| {
            for (band, version) in [("10.0.100", "10.0.112"), ("10.0.400", "10.0.401")] {
                write(
                    &root
                        .dotnet_root
                        .join("sdk-manifests")
                        .join(band)
                        .join("workloadsets")
                        .join(version)
                        .join("x.workloadset.json"),
                    r#"{".": "1.0.0/10.0.100"}"#,
                );
            }
        },
    ),
    (
        "a manifest twice in the stock set",
        &[Part::StockSet],
        Leaves::Changed,
        |root, _| {
            edit_stock(root, |text| {
                let first = text.lines().nth(1).unwrap().to_owned();
                text.replacen(&first, &format!("{first}\n{first}"), 1)
            });
        },
    ),
    (
        "the stock set named in capitals",
        &[Part::StockSet],
        Leaves::Changed,
        |root, _| {
            let file = root.stock_file();
            let text = host_fs::read_to_string(&file).unwrap();
            std::fs::remove_file(&file).unwrap();
            write(&file.with_file_name("baseline.WorkloadSet.json"), &text);
        },
    ),
    (
        "a second file in the stock set",
        &[Part::StockSet],
        Leaves::Changed,
        |root, _| {
            write(&root.stock_folder().join("other.workloadset.json"), "{}");
        },
    ),
    (
        "the stock set's folder of another band",
        &[Part::StockSet],
        Leaves::Changed,
        |root, _| {
            rename_stock(root, "8.0.318-baseline.1.1");
        },
    ),
    (
        "the stock set's folder of its own band",
        &[Part::StockSet],
        Leaves::Changed,
        |root, _| {
            rename_stock(root, "8.0.134-baseline.1.1");
        },
    ),
    (
        "the stock set's folder no baseline's",
        &[Part::StockSet],
        Leaves::Changed,
        |root, _| {
            rename_stock(root, "8.0.425");
        },
    ),
    (
        "an empty stock set folder",
        &[Part::StockSet],
        Leaves::Changed,
        |root, _| {
            std::fs::remove_file(root.stock_file()).unwrap();
        },
    ),
];

/// The folder of a manifest id of either band, picked at random.
fn pick_id(root: &StockRoot, rng: &mut SplitMix64) -> PathBuf {
    let bands = subdirectories(&root.dotnet_root.join("sdk-manifests"));
    let ids: Vec<PathBuf> = bands
        .iter()
        .flat_map(|band| subdirectories(band))
        .filter(|id| name_of(id) != "workloadsets" && !subdirectories(id).is_empty())
        .collect();
    rng.pick(&ids).clone()
}

/// Copies the version `from` of the manifest `id` to `to`.
fn copy_version(id: &Path, from: &str, to: &str) {
    for file in ["WorkloadManifest.json", "WorkloadManifest.targets"] {
        if let Ok(text) = host_fs::read_to_string(id.join(from).join(file)) {
            write(&id.join(to).join(file), &text);
        }
    }
}

/// Copies some manifest to the version `to` beside its own; the manifest's
/// folder.
fn add_version(root: &StockRoot, rng: &mut SplitMix64, to: &str) -> PathBuf {
    let id = pick_id(root, rng);
    let own = subdirectories(&id).remove(0);
    copy_version(&id, name_of(&own), to);
    id
}

fn edit_manifest(root: &StockRoot, rng: &mut SplitMix64, edit: impl Fn(&str) -> String) {
    let manifest = subdirectories(&pick_id(root, rng))
        .remove(0)
        .join("WorkloadManifest.json");
    let text = host_fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, edit(&text)).unwrap();
}

fn edit_stock(root: &StockRoot, edit: impl Fn(&str) -> String) {
    let file = root.stock_file();
    let text = host_fs::read_to_string(&file).unwrap();
    let edited = edit(&text);
    assert_ne!(edited, text, "the edit applies");
    std::fs::write(&file, edited).unwrap();
}

fn rename_stock(root: &StockRoot, to: &str) {
    let from = root.stock_folder();
    std::fs::rename(&from, from.with_file_name(to)).unwrap();
}

/// Gives one manifest of each SDK's an older version beside its own, which only a
/// pin chooses; the pins, as a set's or an install state's members.
fn older_pins(root: &StockRoot) -> String {
    let pins = [
        ("8.0.100", "microsoft.net.sdk.aspire"),
        ("8.0.100", "microsoft.net.sdk.maui"),
        ("10.0.100", "microsoft.net.sdk.maui"),
    ];
    for (band, id) in pins {
        let id = root.dotnet_root.join("sdk-manifests").join(band).join(id);
        let own = subdirectories(&id)
            .pop()
            .expect("the root holds the manifest");
        copy_version(&id, name_of(&own), "1.0.0");
    }
    r#""microsoft.net.sdk.aspire": "1.0.0/8.0.100", "microsoft.net.sdk.maui": "1.0.0/BAND""#
        .to_owned()
}

/// A set of `band` that pins older manifests, `microsoft.net.sdk.maui`'s of the
/// band the SDKs of `band` find it in.
fn add_set(root: &StockRoot, band: &str, version: &str) {
    let manifests = if band.starts_with("8.") {
        "8.0.100"
    } else {
        "10.0.100"
    };
    write(
        &root
            .dotnet_root
            .join("sdk-manifests")
            .join(band)
            .join("workloadsets")
            .join(version)
            .join("x.workloadset.json"),
        &format!("{{{}}}", older_pins(root).replace("BAND", manifests)),
    );
}

/// An install state of each installed SDK's band, under `architecture` or under
/// none.
fn install_state(root: &StockRoot, rng: &mut SplitMix64, architecture: &str) {
    let pins = older_pins(root);
    let text = match rng.below(4) {
        0 => "{}".to_owned(),
        1 => r#"{"useWorkloadSets": true}"#.to_owned(),
        2 => r#"{"useWorkloadSets": false}"#.to_owned(),
        _ => format!("{{\"manifests\": {{{pins}}}}}"),
    };
    for band in ["8.0.400", "10.0.100", "10.0.400"] {
        write(
            &root
                .dotnet_root
                .join("metadata/workloads")
                .join(architecture)
                .join(band)
                .join("InstallState/default.json"),
            &text.replace(
                "BAND",
                if band.starts_with("8.") {
                    "8.0.100"
                } else {
                    "10.0.100"
                },
            ),
        );
    }
}

/// The real root that holds SDK 8 and SDK 10, with one or two of
/// [`PERTURBATIONS`] applied, asked as each of its SDKs: what we commit is that
/// SDK's own resolver's answer, and where the stock set stands and nothing else
/// was put in our way we must commit.
///
/// One claim needs no resolver: SDK 10 answers wherever the stock set stands
/// exactly what it does where the set's last comma is gone.
#[test]
fn perturbed_stock_roots_resolve_as_each_sdk_s_own_resolver_does() {
    let sdks = sdk8_root_sdks();
    let installed: Vec<&str> = sdks.iter().map(|sdk| name_of(sdk)).collect();
    let mut oracles: Vec<(&str, Oracle)> = sdks
        .iter()
        .map(|sdk| (name_of(sdk), Oracle::spawn_on(sdk)))
        .collect();
    let hosts: Vec<&str> = installed.clone();
    let mut rng = SplitMix64(0x5dc8_1134);
    let mut picks: Vec<Vec<&Perturbation>> = PERTURBATIONS.iter().map(|p| vec![p]).collect();
    let singles = picks.len();
    while picks.len() < singles + 60 {
        let (a, b) = (
            rng.below(PERTURBATIONS.len()),
            rng.below(PERTURBATIONS.len()),
        );
        let (first, second) = (&PERTURBATIONS[a.min(b)], &PERTURBATIONS[a.max(b)]);
        let writes = |(_, parts, _, _): &Perturbation| !parts.is_empty();
        let apart = first.1.iter().all(|part| !second.1.contains(part));
        if writes(first) && writes(second) && apart {
            picks.push(vec![first, second]);
        }
    }
    let mut failures = Vec::new();
    let mut committed: std::collections::BTreeMap<&str, usize> = Default::default();
    for pick in &picks {
        let mut root = StockRoot::copy(&hosts);
        for (name, _, _, apply) in pick {
            apply(&mut root, &mut rng);
            root.description.push_str(&format!("{name}; "));
        }
        let leaves =
            |wanted: &[Leaves]| pick.iter().all(|(_, _, leaves, _)| wanted.contains(leaves));
        let stock_stands = leaves(&[Leaves::Ours, Leaves::Stock]);
        for locator in [
            WORKLOAD_MANIFEST_TARGETS_LOCATOR,
            WORKLOAD_AUTO_IMPORT_PROPS_LOCATOR,
        ] {
            let mut answers = Vec::new();
            for (host, oracle) in &mut oracles {
                let ours = root.ours(host, locator);
                let response = root.theirs(oracle, host, locator);
                let theirs: Option<Vec<String>> = (response["ok"] == json!(true)).then(|| {
                    response["paths"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|p| p.as_str().unwrap().to_owned())
                        .collect()
                });
                *committed.entry(host).or_default() += usize::from(ours.is_some());
                let owed = leaves(&[Leaves::Ours]) && theirs.is_some();
                if ours != theirs && (ours.is_some() || owed) {
                    failures.push(format!(
                        "{} {host}, {}{locator}: we answer {ours:#?}, the resolver {response}",
                        if ours.is_some() { "WRONG" } else { "DECLINE" },
                        root.description
                    ));
                }
                answers.push(ours);
            }
            if stock_stands {
                edit_stock(&root, |text| text.replace(",\n}", "\n}"));
                for ((host, _), with_comma) in oracles.iter().zip(&answers) {
                    let without = root.ours(host, locator);
                    if host.starts_with("10.") && &without != with_comma {
                        failures.push(format!(
                            "COMMA {host}, {}{locator}: with the comma {with_comma:#?}, without {without:#?}",
                            root.description
                        ));
                    }
                }
                edit_stock(&root, |text| text.replace("\n}", ",\n}"));
            }
        }
    }
    println!("{} roots, committed {committed:?}", picks.len());
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n\n")
    );
    for host in installed {
        assert!(
            committed[host] >= picks.len() / 3,
            "{host}: the sweep committed too little: {committed:?}"
        );
    }
}
