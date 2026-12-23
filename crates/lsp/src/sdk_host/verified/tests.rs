use super::*;

/// The path of a library named `file` in `host/fxr/<version>` under `root`.
fn at(root: &str, version: &str, file: &str) -> HostfxrPath {
    HostfxrPath::parse(format!("{root}/host/fxr/{version}/{file}").as_bytes()).unwrap()
}

fn listed() -> &'static str {
    verified_hostfxr_versions()
        .next()
        .expect("a listed version")
}

/// The list's lines are canonical versions, sorted and distinct.
#[test]
fn the_list_is_canonical_sorted_and_distinct() {
    let versions: Vec<&str> = verified_hostfxr_versions().collect();
    assert!(!versions.is_empty());
    for version in &versions {
        assert!(canonical_version(version).is_some(), "{version}");
    }
    let mut sorted = versions.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted, versions);
}

/// A listed version's library, in its `host/fxr/<version>` directory, is
/// answered in the server on each graded target, under any root.
#[test]
fn a_listed_library_in_its_layout_is_answered_in_server() {
    for target in GRADED_TARGETS {
        for root in ["", "/nix/store/x-dotnet/share/dotnet", "/a b/c", "//r"] {
            assert!(
                answered_in_server_on(target, &at(root, listed(), HOSTFXR_LIBRARY)),
                "{target:?} {root}"
            );
        }
    }
}

/// Every path one component away from the layout (the layout is read from
/// the bytes, so `.`, `..`, a doubled or trailing `/` inside it are away
/// from it too), or naming a version the list does not hold (including
/// another spelling of a listed one), is answered in a fork.
#[test]
fn every_other_library_is_answered_in_a_fork() {
    let v = listed();
    let lib = HOSTFXR_LIBRARY;
    let other_spellings = [
        format!("0{v}"),
        format!("{v}+build"),
        format!("{v}-rc.1"),
        format!("v{v}"),
        format!("{v}."),
        format!("{v} "),
    ];
    let mut paths: Vec<String> = vec![
        format!("/r/host/fxr/{v}/libhostfxr.so.1"),
        format!("/r/host/fxr/{v}/lib{lib}"),
        format!("/r/host/fxr/{v}/{lib}/"),
        format!("/r/host/fxr/{v}/x/{lib}"),
        format!("/r/host/fxrs/{v}/{lib}"),
        format!("/r/hosts/fxr/{v}/{lib}"),
        format!("/r/Host/fxr/{v}/{lib}"),
        format!("/r/fxr/{v}/{lib}"),
        format!("/host/{v}/{lib}"),
        format!("/{v}/{lib}"),
        format!("/{lib}"),
        format!("/r/host/fxr/{v}/../{v}/{lib}"),
        format!("/r/host/fxr/{v}/./{lib}"),
        format!("/r/host/fxr/{v}//{lib}"),
        format!("/r/host//fxr/{v}/{lib}"),
        format!("/r/host/./fxr/{v}/{lib}"),
        format!("/r/host/fxr/x/../{v}/{lib}"),
        format!("/r/host/fxr/0.0.1/{lib}"),
        format!("/r/host/fxr/99.0.0/{lib}"),
    ];
    paths.extend(
        other_spellings
            .iter()
            .map(|s| format!("/r/host/fxr/{s}/{lib}")),
    );
    for path in paths {
        let library = HostfxrPath::parse(path.as_bytes()).unwrap();
        for target in GRADED_TARGETS {
            assert!(
                !answered_in_server_on(target, &library),
                "{target:?} {path}"
            );
        }
    }
}

/// A listed library in its layout is answered in-process exactly on the two
/// graded targets: every other pairing of {macOS, glibc Linux, musl Linux}
/// with {aarch64, x86_64} is answered in a fork, aarch64 Linux among them.
#[test]
fn a_listed_library_is_answered_in_server_only_on_a_graded_target() {
    let library = at("/r", listed(), HOSTFXR_LIBRARY);
    let mut in_server = Vec::new();
    for arch in ["aarch64", "x86_64"] {
        for (os, env) in [("macos", ""), ("linux", "gnu"), ("linux", "musl")] {
            let target = Target { arch, os, env };
            if answered_in_server_on(target, &library) {
                in_server.push(target);
            }
        }
    }
    assert_eq!(in_server, GRADED_TARGETS);
    // And on a graded target an unlisted library is still answered in a fork.
    for target in GRADED_TARGETS {
        assert!(!answered_in_server_on(
            target,
            &at("/r", "0.0.1", HOSTFXR_LIBRARY)
        ));
    }
}

/// The Nix system a target is, for the systems the grading set could name:
/// Nix's `*-linux` systems are glibc.
fn nix_system(system: &str) -> Target {
    let (arch, os, env) = match system {
        "aarch64-darwin" => ("aarch64", "macos", ""),
        "x86_64-darwin" => ("x86_64", "macos", ""),
        "aarch64-linux" => ("aarch64", "linux", "gnu"),
        "x86_64-linux" => ("x86_64", "linux", "gnu"),
        other => panic!("nix/hostfxr-grading.nix names {other}, which no target here is"),
    };
    Target { arch, os, env }
}

/// The graded targets are exactly the systems `nix/hostfxr-grading.nix`
/// grades on (its `systems` line), so a system added there without its
/// target here, or the reverse, fails.
#[test]
fn the_graded_targets_are_the_nix_systems() {
    let nix = crate::observed::host_fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../nix/hostfxr-grading.nix"),
    )
    .expect("nix/hostfxr-grading.nix");
    let lines: Vec<&str> = nix
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("systems = "))
        .collect();
    let [line] = lines.as_slice() else {
        panic!("nix/hostfxr-grading.nix has no one `systems = ` line: {lines:?}");
    };
    let list = line
        .strip_prefix("systems = [")
        .and_then(|rest| rest.strip_suffix("];"))
        .unwrap_or_else(|| panic!("the `systems` line is no one-line list: {line}"));
    let mut systems: Vec<Target> = list
        .split_whitespace()
        .map(|quoted| {
            nix_system(
                quoted
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .unwrap_or_else(|| panic!("{quoted} is not a quoted system")),
            )
        })
        .collect();
    let mut graded = GRADED_TARGETS.to_vec();
    let key = |t: &Target| (t.arch, t.os, t.env);
    systems.sort_by_key(key);
    graded.sort_by_key(key);
    assert_eq!(systems, graded);
}
