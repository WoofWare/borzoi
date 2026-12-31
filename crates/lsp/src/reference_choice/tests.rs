//! What the comparison with real builds doesn't reach: every way to be
//! unsettled, at any size of clash, and which names count as one.

use proptest::prelude::*;

use super::*;
use crate::observed::host_fs;
use borzoi_assembly::Version;

fn identity(name: &str, version: u16, token: Option<u8>) -> AssemblyIdentity {
    AssemblyIdentity {
        name: name.to_string(),
        version: Version {
            major: 1,
            minor: 0,
            build: version,
            revision: 0,
        },
        public_key_token: token.map(|b| [b; 8]),
    }
}

const PACKAGE: ReferenceOrigin = ReferenceOrigin::Package {
    may_be_replaced: false,
};
const REPLACEABLE: ReferenceOrigin = ReferenceOrigin::Package {
    may_be_replaced: true,
};

#[derive(Debug, Clone)]
struct Dll {
    path: String,
    origin: ReferenceOrigin,
    /// `None` if we couldn't read it.
    identity: Option<AssemblyIdentity>,
}

fn fates(dlls: &[Dll]) -> Vec<Fate> {
    let refs: Vec<Reference<'_>> = dlls
        .iter()
        .map(|dll| (Path::new(&dll.path), dll.origin, dll.identity.as_ref()))
        .collect();
    choose(&refs)
}

fn dll(
    folder: &str,
    file: &str,
    name: &str,
    version: u16,
    token: Option<u8>,
    origin: ReferenceOrigin,
) -> Dll {
    Dll {
        path: format!("/{folder}/{file}.dll"),
        origin,
        identity: Some(identity(name, version, token)),
    }
}

/// DLLs drawn from few enough names, files, versions and tokens that most of
/// them clash, and settled clashes are common.
fn references() -> impl Strategy<Value = Vec<Dll>> {
    let name = || prop_oneof![8 => Just("A"), 1 => Just("a"), 1 => Just("B")];
    let origin = proptest::sample::select(vec![
        PACKAGE,
        PACKAGE,
        REPLACEABLE,
        REPLACEABLE,
        ReferenceOrigin::Framework,
        ReferenceOrigin::Framework,
        ReferenceOrigin::Elsewhere,
    ]);
    let token = prop_oneof![8 => Just(None), 1 => Just(Some(1))];
    let one = (name(), name(), 0u16..5, token, origin, 0u8..12);
    proptest::collection::vec(one, 1..5).prop_map(|drawn| {
        drawn
            .into_iter()
            .enumerate()
            .map(|(i, (file, name, version, token, origin, unread))| Dll {
                identity: (unread != 0).then(|| identity(name, version, token)),
                ..dll(&i.to_string(), file, name, version, token, origin)
            })
            .collect()
    })
}

/// The rule of the module's docs, asked of one DLL at a time, where `A` and `a`
/// are the only names that may be one.
fn expected(dlls: &[Dll], i: usize) -> Fate {
    if dlls[i].identity.is_none() {
        return Fate::Used;
    }
    let names = |dll: &Dll| {
        let file = dll.path[3..].to_lowercase();
        let name = dll.identity.as_ref().map(|id| id.name.to_lowercase());
        (file, name)
    };
    let mut clash = vec![i];
    loop {
        let more: Vec<usize> = (0..dlls.len())
            .filter(|j| !clash.contains(j))
            .filter(|&j| {
                clash.iter().any(|&k| {
                    let ((file, name), (other_file, other_name)) =
                        (names(&dlls[j]), names(&dlls[k]));
                    file == other_file || (name.is_some() && name == other_name)
                })
            })
            .collect();
        if more.is_empty() {
            break;
        }
        clash.extend(more);
    }
    if clash == [i] {
        return Fate::Used;
    }
    let beats_all = |w: usize| {
        let winner = &dlls[w];
        let Some(winning) = &winner.identity else {
            return false;
        };
        winner.origin != REPLACEABLE
            && clash.iter().all(|&j| {
                let other = &dlls[j];
                other.origin != ReferenceOrigin::Elsewhere
                    && other.path[3..] == winner.path[3..]
                    && other.identity.as_ref().is_some_and(|id| {
                        id.name == winning.name
                            && id.public_key_token == winning.public_key_token
                            && (j == w || id.version < winning.version)
                    })
            })
    };
    match clash.iter().find(|&&w| beats_all(w)) {
        Some(&w) if w == i => Fate::Used,
        Some(_) => Fate::Superseded,
        None => Fate::Unsettled,
    }
}

proptest! {
    #[test]
    fn only_the_highest_of_packages_and_the_framework_settles_a_clash(dlls in references()) {
        let fates = fates(&dlls);
        for (i, fate) in fates.iter().enumerate() {
            prop_assert_eq!(*fate, expected(&dlls, i), "DLL {}", i);
        }
    }
}

/// Each condition of the rule, broken alone.
#[test]
fn a_clash_is_settled_only_if_every_condition_holds() {
    let framework = ReferenceOrigin::Framework;
    let old = dll("old", "X", "X", 1, None, framework);
    let settled = [Fate::Superseded, Fate::Used];
    let unsettled = [Fate::Unsettled, Fate::Unsettled];
    for (what, other, wanted) in [
        ("settled", dll("new", "X", "X", 2, None, PACKAGE), settled),
        (
            "a list may say otherwise",
            dll("new", "X", "X", 2, None, REPLACEABLE),
            unsettled,
        ),
        (
            "a project's",
            dll("new", "X", "X", 2, None, ReferenceOrigin::Elsewhere),
            unsettled,
        ),
        ("a tie", dll("new", "X", "X", 1, None, PACKAGE), unsettled),
        (
            "another token",
            dll("new", "X", "X", 2, Some(1), PACKAGE),
            unsettled,
        ),
        (
            "another file name",
            dll("new", "Y", "X", 2, None, PACKAGE),
            unsettled,
        ),
        (
            "the file name in another case",
            dll("new", "x", "X", 2, None, PACKAGE),
            unsettled,
        ),
        (
            "another assembly name",
            dll("new", "X", "Y", 2, None, PACKAGE),
            unsettled,
        ),
    ] {
        assert_eq!(fates(&[old.clone(), other.clone()]), wanted, "{what}");
        let turned = [wanted[1], wanted[0]];
        assert_eq!(fates(&[other, old.clone()]), turned, "{what}, turned round");
    }
    // A package that the framework may replace still loses to a higher version.
    let new = dll("new", "X", "X", 2, None, framework);
    let replaceable = dll("old", "X", "X", 1, None, REPLACEABLE);
    assert_eq!(fates(&[replaceable, new]), settled);
}

#[test]
fn a_file_mentioned_twice_is_one_dll() {
    let framework = dll("pack", "X", "X", 2, None, ReferenceOrigin::Framework);
    let package = Dll {
        origin: REPLACEABLE,
        ..framework.clone()
    };
    let older = dll("old", "X", "X", 1, None, PACKAGE);
    assert_eq!(
        fates(&[package.clone(), framework.clone()]),
        [Fate::Used, Fate::Superseded]
    );
    assert_eq!(
        fates(&[package, older, framework]),
        [Fate::Used, Fate::Superseded, Fate::Superseded]
    );
}

/// Any two names that differ only by a character and its upper or lower case
/// count as one, whichever of Unicode's mappings or of the Turkish ones is used.
#[test]
fn every_case_rule_names_the_same_dll() {
    let has_case = |c: &char| !c.to_uppercase().eq([*c]) || !c.to_lowercase().eq([*c]);
    for c in (char::MIN..=char::MAX).filter(has_case) {
        let own = any_case(&format!("x{c}y"));
        let cases = [c.to_uppercase().to_string(), c.to_lowercase().to_string()];
        for other in cases {
            assert_eq!(own, any_case(&format!("x{other}y")), "{c:?} and {other:?}");
        }
    }
    for (a, b) in [
        ("Straße", "STRASSE"),
        ("STRAẞE", "strasse"),
        ("Fish", "FİSH"),
        ("FISH", "fısh"),
        ("ΣΑΣ", "σας"),
        ("\u{212a}elvin", "kelvin"),
    ] {
        assert_eq!(any_case(a), any_case(b), "{a} and {b}");
    }
    assert_ne!(any_case("Shared"), any_case("Shared2"));
}

/// A framework's list is read as the SDK's task reads it, and one that we can't
/// read may say anything.
#[test]
fn a_framework_may_replace_what_its_list_says() {
    let folder = tempfile::TempDir::new().unwrap();
    let pack = |name: &str| folder.path().join(name);
    let ask = |dll: &Path, id: &str, version: &str| {
        let observer = crate::observed::Unobserved::Harness.msbuild_observer();
        crate::project_assets::framework::may_replace(dll, id, version, &observer)
    };
    let listed = pack("X.Ref/8.0.0");
    std::fs::create_dir_all(listed.join("data")).unwrap();
    std::fs::write(
        listed.join("data/PackageOverrides.txt"),
        "One|1.0.0\r\nTwo|2.0.0;Three|3.0.0 Four|4.0.0\nOdd|x\n",
    )
    .unwrap();
    let dll = listed.join("ref/net8.0/D.dll");
    for (id, version, may) in [
        ("One", "1.0.0", true),
        ("one", "1.0.0-beta", true),
        ("One", "1.0.1", false),
        ("Two", "2.0.0", true),
        ("Three", "3.0.0", true),
        ("Three", "3.0.0.1", false),
        ("Four", "4.0.0", true),
        ("Odd", "9.0.0", true),
        ("One", "not a version", true),
        ("Unlisted", "0.0.1", false),
    ] {
        assert_eq!(ask(&dll, id, version), may, "{id} {version}");
    }
    assert!(ask(&pack("Y.Ref/8.0.0/ref/net8.0/D.dll"), "One", "9.0.0"));
    for old in [
        "netstandard.library/2.0.3/build/netstandard2.0/ref/D.dll",
        "microsoft.netcore.app/2.1.0/ref/netcoreapp2.1/D.dll",
    ] {
        assert!(ask(&pack(old), "One", "4.4.0"), "{old}");
        assert!(!ask(&pack(old), "One", "4.4.1"), "{old}");
    }
}

/// `framework::may_replace` takes the SDK's own lists, of what the older
/// frameworks replace, to stop at version 4.4.0.
#[test]
fn the_sdks_own_lists_stop_at_4_4_0() {
    let root = std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT unset; run under `nix develop`");
    let sdks = Path::new(&root).join("sdk");
    let mut lists = 0;
    for sdk in host_fs::read_dir(sdks).unwrap() {
        let targets = sdk.unwrap().path().join(
            "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.DefaultPackageConflictOverrides.targets",
        );
        let Ok(targets) = host_fs::read_to_string(targets) else {
            continue;
        };
        let frameworks: Vec<&str> = targets
            .split("<PackageConflictOverrides Include=\"")
            .skip(1)
            .filter_map(|list| Some(list.split_once('"')?.0))
            .collect();
        assert_eq!(frameworks, ["Microsoft.NETCore.App", "NETStandard.Library"]);
        let limit = borzoi_nuget::NuGetVersion::parse("4.4.0").unwrap();
        let mut entries = 0;
        for line in targets.lines() {
            let Some((id, version)) = line.trim().trim_end_matches(';').split_once('|') else {
                continue;
            };
            let version = borzoi_nuget::NuGetVersion::parse(version).unwrap();
            assert!(version <= limit, "{id} up to {version:?}");
            entries += 1;
        }
        assert!(entries > 50, "only {entries} entries");
        lists += 1;
    }
    assert!(lists > 0, "no SDK has the list");
}
