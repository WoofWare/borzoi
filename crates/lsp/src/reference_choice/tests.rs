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
    file_version: Option<FileVersion>,
    contents: Option<u128>,
}

fn fates(dlls: &[Dll]) -> Vec<Fate> {
    let refs: Vec<Reference<'_>> = dlls
        .iter()
        .map(|dll| {
            let manifest = dll.identity.as_ref().map(|identity| Manifest {
                identity,
                file_version: dll.file_version,
                contents: dll.contents,
            });
            (Path::new(&dll.path), dll.origin, manifest)
        })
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
        file_version: Some([1, 0, 0, 0]),
        contents: None,
    }
}

/// DLLs drawn from few enough names, files, versions and tokens that most of
/// them clash, and settled clashes are common. Some are copies of others.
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
    let file_version = proptest::sample::select(vec![None, Some(1), Some(1), Some(2)]);
    let identity_drawn = (name(), 0u16..3, token, file_version);
    let one = (name(), identity_drawn, origin, 0u8..12, 0u8..4);
    proptest::collection::vec(one, 1..5).prop_map(|drawn| {
        let mut dlls: Vec<Dll> = Vec::new();
        for (i, (file, (name, version, token, file_version), origin, unread, copy)) in
            drawn.into_iter().enumerate()
        {
            let mut new = Dll {
                file_version: file_version.map(|v| [v, 0, 0, 0]),
                contents: Some(i as u128),
                ..dll(&i.to_string(), file, name, version, token, origin)
            };
            if let (0, Some(copied)) = (copy, dlls.last()) {
                new.identity.clone_from(&copied.identity);
                new.file_version = copied.file_version;
                new.contents = copied.contents;
            }
            if unread == 0 {
                new.identity = None;
            }
            dlls.push(new);
        }
        dlls
    })
}

/// The DLLs that share a name with the `i`th, directly or through others, and the
/// `i`th itself. `A` and `a` are the only names here that count as one.
fn clash_of(dlls: &[Dll], i: usize) -> Vec<usize> {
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
            return clash;
        }
        clash.extend(more);
    }
}

/// Which of two DLLs with one file name the SDK's task keeps, or `None` if it
/// can't decide. `replaced` says whether the framework replaces the packages that
/// it may.
fn task_keeps(dlls: &[Dll], a: usize, b: usize, replaced: bool) -> Option<usize> {
    let framework = |i: usize| dlls[i].origin == ReferenceOrigin::Framework;
    let gone = |i: usize| replaced && dlls[i].origin == REPLACEABLE;
    if framework(a) && gone(b) {
        return Some(a);
    }
    if framework(b) && gone(a) {
        return Some(b);
    }
    let version = |i: usize| dlls[i].identity.as_ref().unwrap().version;
    if version(a) != version(b) {
        return Some(if version(a) > version(b) { a } else { b });
    }
    let (file_a, file_b) = (dlls[a].file_version?, dlls[b].file_version?);
    if file_a != file_b {
        return Some(if file_a > file_b { a } else { b });
    }
    match (framework(a), framework(b)) {
        (true, false) => Some(a),
        (false, true) => Some(b),
        _ => None,
    }
}

/// The DLLs of `order` that reach the compiler: the task takes them one by one,
/// compares each with the winner so far of its file name, and keeps both if it
/// can't decide. A later winner over that one beats both.
fn reaching_the_compiler(dlls: &[Dll], order: &[usize], replaced: bool) -> Vec<usize> {
    let mut reached = Vec::new();
    let mut by_file: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for &i in order {
        if dlls[i].origin == ReferenceOrigin::Elsewhere {
            reached.push(i);
            continue;
        }
        let kept = by_file.entry(&dlls[i].path[3..]).or_default();
        match kept.first().map(|&w| (w, task_keeps(dlls, w, i, replaced))) {
            None | Some((_, None)) => kept.push(i),
            Some((w, Some(winner))) if winner == w => {}
            Some(_) => *kept = vec![i],
        }
    }
    reached.extend(by_file.into_values().flatten());
    reached
}

fn orders(of: &[usize]) -> Vec<Vec<usize>> {
    if of.is_empty() {
        return vec![Vec::new()];
    }
    (0..of.len())
        .flat_map(|i| {
            let mut rest = of.to_vec();
            let first = rest.remove(i);
            orders(&rest).into_iter().map(move |mut order| {
                order.insert(0, first);
                order
            })
        })
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(10_000))]

    /// Whatever the order of the references, and whatever the framework replaces,
    /// nothing reaches the compiler from a settled clash but the DLL that we use,
    /// or a copy of it.
    #[test]
    fn a_settled_clash_leaves_the_compiler_no_choice(dlls in references()) {
        let fates = fates(&dlls);
        for i in 0..dlls.len() {
            let clash = clash_of(&dlls, i);
            let used: Vec<usize> =
                clash.iter().copied().filter(|&j| fates[j] == Fate::Used).collect();
            if clash == [i] {
                prop_assert_eq!(fates[i], Fate::Used);
                continue;
            }
            if clash.iter().any(|&j| dlls[j].identity.is_none()) {
                let wanted = match &dlls[i].identity {
                    Some(_) => Fate::Unsettled,
                    None => Fate::Used,
                };
                prop_assert_eq!(fates[i], wanted);
                continue;
            }
            let unsettled = clash.iter().filter(|&&j| fates[j] == Fate::Unsettled).count();
            if unsettled > 0 {
                prop_assert_eq!(unsettled, clash.len());
                continue;
            }
            prop_assert_eq!(used.len(), 1);
            for order in orders(&clash) {
                for replaced in [false, true] {
                    for j in reaching_the_compiler(&dlls, &order, replaced) {
                        prop_assert_eq!(dlls[j].contents, dlls[used[0]].contents);
                    }
                }
            }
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
        (
            "a tie, which the framework wins",
            dll("new", "X", "X", 1, None, PACKAGE),
            [Fate::Used, Fate::Superseded],
        ),
        (
            "a tie, and the package's file version is higher",
            Dll {
                file_version: Some([1, 0, 0, 1]),
                ..dll("new", "X", "X", 1, None, PACKAGE)
            },
            settled,
        ),
        (
            "the same, but a list may say otherwise",
            Dll {
                file_version: Some([1, 0, 0, 1]),
                ..dll("new", "X", "X", 1, None, REPLACEABLE)
            },
            unsettled,
        ),
        (
            "a tie, and we can't compare file versions",
            Dll {
                file_version: None,
                ..dll("new", "X", "X", 1, None, PACKAGE)
            },
            unsettled,
        ),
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

/// Two copies of one file are as good as one, wherever they come from. A third DLL
/// still has to lose to one of them.
#[test]
fn copies_of_one_file_are_settled() {
    let copy = |folder: &str, origin| Dll {
        contents: Some(1),
        ..dll(folder, "X", "X", 1, None, origin)
    };
    let (used, dropped, unsettled) = (Fate::Used, Fate::Superseded, Fate::Unsettled);
    let elsewhere = ReferenceOrigin::Elsewhere;
    let two = [copy("a", PACKAGE), copy("b", PACKAGE)];
    assert_eq!(fates(&two), [used, dropped]);
    let two = [copy("a", elsewhere), copy("b", elsewhere)];
    assert_eq!(fates(&two), [used, dropped]);
    let other = |version| Dll {
        contents: Some(2),
        ..dll("c", "X", "X", version, None, PACKAGE)
    };
    let three = |version| [copy("a", PACKAGE), copy("b", PACKAGE), other(version)];
    assert_eq!(fates(&three(0)), [used, dropped, dropped]);
    assert_eq!(fates(&three(1)), [unsettled; 3]);
    assert_eq!(fates(&three(2)), [dropped, dropped, used]);
    // The framework may replace the first package, and its DLL then drives out both.
    let framework = Dll {
        contents: Some(3),
        ..dll("d", "X", "X", 0, None, ReferenceOrigin::Framework)
    };
    let three = [copy("a", REPLACEABLE), copy("b", PACKAGE), framework];
    assert_eq!(fates(&three), [unsettled; 3]);
}

#[test]
fn a_file_version_is_read_only_if_it_is_plain() {
    for (text, version) in [
        ("1.2.3.4", Some([1, 2, 3, 4])),
        ("1.2", Some([1, 2, 0, 0])),
        ("4.6.26419.02", Some([4, 6, 26419, 2])),
        ("65536.0.0.0", None),
        ("1.2.3.4.5", None),
        ("1.2.3-beta", None),
        ("1..2", None),
        ("+1", None),
        ("", None),
    ] {
        assert_eq!(file_version(text), version, "{text:?}");
    }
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
