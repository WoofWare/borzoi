//! [`choose_hostfxr`] held to hostfxr's own version order: over sets of
//! canonical version names, the name it chooses is the SDK the devshell's
//! real hostfxr resolves, with no `global.json`, among SDK directories of
//! the same names. Its reference model and hostile names are graded in the
//! crate's `sdk_host::tests`.
//!
//! Unix only: the helper is.
#![cfg(unix)]

use std::path::{Path, PathBuf};

use borzoi::sdk_host::{ResultKey, ask_hostfxr, choose_hostfxr};
use proptest::prelude::*;

use crate::common::host_fs;
use crate::common::hostfxr::{helper, hostfxr_path, real_hostfxr};

/// An SDK directory named `version` under `sdk`, holding the `dotnet.dll`
/// hostfxr requires.
fn sdk_dir(sdk: &Path, version: &str) {
    std::fs::create_dir_all(sdk.join(version)).unwrap();
    std::fs::write(sdk.join(version).join("dotnet.dll"), "").unwrap();
}

/// A canonical version's name built from parts: numbers without leading
/// zeros within `i32`, and up to three prerelease identifiers (numbers,
/// letters, hyphens).
fn canonical_name() -> impl Strategy<Value = String> {
    let number = prop_oneof![
        Just("0"),
        Just("1"),
        Just("2"),
        Just("9"),
        Just("10"),
        Just("100"),
        Just("2147483647"),
    ];
    let identifier = prop_oneof![
        Just("0"),
        Just("1"),
        Just("2"),
        Just("10"),
        Just("rc"),
        Just("preview"),
        Just("alpha"),
        Just("a-1"),
        Just("-"),
        Just("beta"),
    ];
    (
        [number.clone(), number.clone(), number],
        proptest::collection::vec(identifier, 0..4),
    )
        .prop_map(|(core, pre)| {
            let mut name = core.join(".");
            if !pre.is_empty() {
                name.push('-');
                name.push_str(&pre.join("."));
            }
            name
        })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    /// Over listings of distinct canonical names, each holding its library,
    /// [`choose_hostfxr`] names the version hostfxr's own order puts
    /// highest: the SDK hostfxr resolves, with no `global.json`, among SDK
    /// directories of the same names. (hostfxr takes the strictly greater
    /// of two versions, so two names it ordered alike would show as the
    /// first listed, and the choice would not be one name whatever the
    /// listing's order.)
    #[test]
    fn the_hostfxr_chosen_is_the_one_hostfxr_orders_highest(
        names in proptest::collection::btree_set(canonical_name(), 1..6),
    ) {
        let dir = tempfile::TempDir::new().unwrap();
        let scratch = host_fs::canonicalize(dir.path()).unwrap();
        let root = scratch.join("install");
        for name in &names {
            sdk_dir(&root.join("sdk"), name);
        }
        let working = scratch.join("working");
        std::fs::create_dir_all(&working).unwrap();
        let answer = ask_hostfxr(
            helper(),
            &hostfxr_path(&real_hostfxr()),
            &hostfxr_path(&root),
            &hostfxr_path(&working),
        )
        .unwrap();
        let resolved: Vec<PathBuf> = answer
            .values
            .iter()
            .filter(|(key, _)| *key == ResultKey::ResolvedSdkDir)
            .map(|(_, value)| PathBuf::from(String::from_utf8(value.clone()).unwrap()))
            .collect();
        let [resolved] = resolved.try_into().unwrap();
        let highest = resolved.file_name().unwrap().to_str().unwrap().to_owned();
        let chosen = choose_hostfxr(names.iter().map(|n| (std::ffi::OsStr::new(n), true)))
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        prop_assert_eq!(chosen, highest);
    }
}
