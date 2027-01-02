//! What the comparison with real builds doesn't reach: every way to be
//! unsettled, at any size of clash, and which names count as one.

use proptest::prelude::*;

use std::collections::BTreeSet;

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
const FRAMEWORK_PACKAGE: ReferenceOrigin = ReferenceOrigin::FrameworkPackage;

/// A targeting pack whose list gives these versions, in the numbers of
/// [`identity`].
fn pack(version: u16, file_version: Option<FileVersion>) -> ReferenceOrigin {
    ReferenceOrigin::TargetingPack {
        version: identity("", version, None).version,
        file_version,
    }
}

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
    let listed = (0u16..3, proptest::option::of(1u16..3));
    let origin = prop_oneof![
        3 => Just(PACKAGE),
        2 => Just(REPLACEABLE),
        2 => listed.prop_map(|(version, file)| pack(version, file.map(|v| [v, 0, 0, 0]))),
        1 => Just(FRAMEWORK_PACKAGE),
        1 => Just(ReferenceOrigin::Elsewhere),
        1 => Just(ReferenceOrigin::Doubtful),
    ];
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

/// What we don't know of a build.
#[derive(Debug, Clone, Copy)]
struct Build {
    /// A bit for each package that the framework replaces.
    replaced: u8,
    /// Whether the packs rank against their place in the list, and not by it.
    turned: bool,
    /// Which file versions the DLLs have that we know none of.
    unknown: u16,
}

/// Which of two DLLs with one file name the SDK's task keeps, or `None` if it
/// can't decide.
fn task_keeps(dlls: &[Dll], a: usize, b: usize, build: Build) -> Option<usize> {
    let Build {
        replaced,
        turned,
        unknown,
    } = build;
    let pack = |i: usize| matches!(dlls[i].origin, ReferenceOrigin::TargetingPack { .. });
    let framework = |i: usize| pack(i) || dlls[i].origin == FRAMEWORK_PACKAGE;
    let gone = |i: usize| dlls[i].origin == REPLACEABLE && replaced & (1 << i) != 0;
    if framework(a) && gone(b) {
        return Some(a);
    }
    if framework(b) && gone(a) {
        return Some(b);
    }
    let versions = |i: usize| match dlls[i].origin {
        ReferenceOrigin::TargetingPack {
            version,
            file_version,
        } => (version, file_version),
        _ => (
            dlls[i].identity.as_ref().unwrap().version,
            dlls[i].file_version,
        ),
    };
    let ((version_a, file_a), (version_b, file_b)) = (versions(a), versions(b));
    if version_a != version_b {
        return Some(if version_a > version_b { a } else { b });
    }
    let file = |i: usize, known: Option<FileVersion>| {
        let contents = dlls[i].contents.unwrap() as u16;
        known.unwrap_or([contents * unknown % 4, 0, 0, 0])
    };
    let (file_a, file_b) = (file(a, file_a), file(b, file_b));
    if file_a != file_b {
        return Some(if file_a > file_b { a } else { b });
    }
    match (pack(a), pack(b)) {
        (true, false) => Some(a),
        (false, true) => Some(b),
        (true, true) => Some(if (a < b) != turned { a } else { b }),
        (false, false) => None,
    }
}

/// The DLLs of `order` that reach the compiler, as the SDK's
/// `ConflictResolver.ResolveConflicts` works it out: it takes them one by one, and
/// compares each with the winner so far of its file name. What ties with a winner
/// is kept aside, and compared again only when that winner loses.
fn reaching_the_compiler(dlls: &[Dll], order: &[usize], build: Build) -> BTreeSet<usize> {
    let keeps = |a, b| task_keeps(dlls, a, b, build);
    let mut reached: BTreeSet<usize> = order.iter().copied().collect();
    let mut winners: BTreeMap<&str, usize> = BTreeMap::new();
    let mut tied: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for &i in order {
        if dlls[i].origin == ReferenceOrigin::Elsewhere {
            continue;
        }
        let file = &dlls[i].path[3..];
        let Some(&before) = winners.get(file) else {
            winners.insert(file, i);
            continue;
        };
        let Some(winner) = keeps(before, i) else {
            tied.entry(file).or_insert_with(|| vec![before]).push(i);
            continue;
        };
        let loser = if winner == i { before } else { i };
        winners.insert(file, winner);
        reached.remove(&loser);
        let Some(aside) = tied.get(file).filter(|aside| aside.contains(&loser)) else {
            continue;
        };
        let mut still = Vec::new();
        for &other in aside.iter().filter(|&&other| other != loser) {
            match keeps(winner, other) {
                Some(kept) if kept == winner => {
                    reached.remove(&other);
                }
                Some(_) => {}
                None => {
                    if still.is_empty() {
                        still.push(winner);
                    }
                    still.push(other);
                }
            }
        }
        if still.is_empty() {
            tied.remove(file);
        } else {
            tied.insert(file, still);
        }
    }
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
    #![proptest_config(ProptestConfig::with_cases(3_000))]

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
            if clash.iter().any(|&j| dlls[j].origin == ReferenceOrigin::Doubtful) {
                prop_assert_eq!(fates[i], Fate::Unsettled);
                continue;
            }
            let unsettled = clash.iter().filter(|&&j| fates[j] == Fate::Unsettled).count();
            if unsettled > 0 {
                prop_assert_eq!(unsettled, clash.len());
                continue;
            }
            prop_assert_eq!(used.len(), 1);
            let builds: Vec<Build> = (0..1 << dlls.len())
                .flat_map(|replaced| {
                    (0..3).flat_map(move |unknown| {
                        [false, true].map(|turned| Build { replaced, turned, unknown })
                    })
                })
                .collect();
            for order in orders(&clash) {
                for &build in &builds {
                    for j in reaching_the_compiler(&dlls, &order, build) {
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
    let framework = pack(1, Some([1, 0, 0, 0]));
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
    let new = dll("new", "X", "X", 2, None, pack(2, None));
    let replaceable = dll("old", "X", "X", 1, None, REPLACEABLE);
    assert_eq!(fates(&[replaceable, new]), settled);
}

/// The SDK takes a targeting pack's versions from the pack's list, and prefers only a
/// targeting pack's DLL if all else ties.
#[test]
fn a_framework_goes_by_its_list_and_only_a_pack_wins_a_tie() {
    let package = |file| Dll {
        file_version: Some([file, 0, 0, 0]),
        ..dll("new", "X", "X", 1, None, PACKAGE)
    };
    let (framework, packages) = (
        [Fate::Used, Fate::Superseded],
        [Fate::Superseded, Fate::Used],
    );
    let unsettled = [Fate::Unsettled; 2];
    for (origin, file, wanted) in [
        // `Accessibility.dll` says 4.0.0.0 of itself, and its pack says 10.0.0.0.
        (pack(1, Some([10, 0, 0, 0])), 4, framework),
        (pack(1, Some([10, 0, 0, 0])), 10, framework),
        (pack(1, Some([10, 0, 0, 0])), 11, packages),
        (pack(1, None), 4, unsettled),
        (pack(2, None), 4, framework),
        (FRAMEWORK_PACKAGE, 1, unsettled),
        (FRAMEWORK_PACKAGE, 2, packages),
        (FRAMEWORK_PACKAGE, 0, framework),
    ] {
        let old = dll("old", "X", "X", 1, None, origin);
        assert_eq!(fates(&[old, package(file)]), wanted, "{origin:?} {file}");
    }
}

/// The framework may replace one of two packages that tie. The task then drops
/// that one, and never compares the other with what comes later.
#[test]
fn a_loser_that_ties_with_a_replaceable_one_may_be_left_over() {
    let low = |folder, origin| dll(folder, "X", "X", 1, None, origin);
    let high = dll("high", "X", "X", 2, None, PACKAGE);
    let framework = dll("old", "X", "X", 0, None, FRAMEWORK_PACKAGE);
    let all = |origin| {
        let lows = [low("a", origin), low("b", PACKAGE)];
        fates(&[&lows[..], &[high.clone(), framework.clone()]].concat())
    };
    assert_eq!(all(REPLACEABLE), [Fate::Unsettled; 4]);
    let (used, dropped) = (Fate::Used, Fate::Superseded);
    assert_eq!(all(PACKAGE), [dropped, dropped, used, dropped]);
}

/// A targeting pack's list, as the packs write it.
#[test]
fn a_targeting_packs_versions_come_from_its_list() {
    let folder = tempfile::TempDir::new().unwrap();
    let origin = |pack: &str, dll: &str| {
        let observer = crate::observed::Unobserved::Harness.msbuild_observer();
        let dll = folder.path().join(pack).join("ref/net10.0").join(dll);
        crate::project_assets::framework::origin_of(&dll, &observer)
    };
    for (pack, list) in [
        (
            "listed",
            "<FileList Name=\"X\">\n  <File Type=\"Managed\" Path=\"ref/net10.0/A.dll\" \
             AssemblyVersion=\"0.0.2.0\" FileVersion=\"10.0.25.52411\" />\n  \
             <File Path=\"ref/net10.0/B.dll\" AssemblyVersion=\"0.0.2.0\" />\n  \
             <File Path=\"ref/net10.0/C.dll\" />\n</FileList>",
        ),
        ("unreadable", "<FileList"),
    ] {
        let data = folder.path().join(pack).join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("FrameworkList.xml"), list).unwrap();
    }
    let version = Version {
        major: 0,
        minor: 0,
        build: 2,
        revision: 0,
    };
    let listed = |file_version| ReferenceOrigin::TargetingPack {
        version,
        file_version,
    };
    assert_eq!(origin("listed", "A.dll"), listed(Some([10, 0, 25, 52411])));
    assert_eq!(origin("listed", "B.dll"), listed(None));
    assert_eq!(origin("listed", "C.dll"), ReferenceOrigin::Elsewhere);
    assert_eq!(origin("listed", "D.dll"), ReferenceOrigin::Elsewhere);
    assert_eq!(origin("unreadable", "A.dll"), ReferenceOrigin::Elsewhere);
    assert_eq!(origin("none", "A.dll"), FRAMEWORK_PACKAGE);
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
        ..dll("d", "X", "X", 0, None, FRAMEWORK_PACKAGE)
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
    let framework = dll("pack", "X", "X", 2, None, pack(2, None));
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
        fates(&[package.clone(), older, framework.clone()]),
        [Fate::Used, Fate::Superseded, Fate::Superseded]
    );
    let projects = dll("own", "X", "X", 3, None, ReferenceOrigin::Elsewhere);
    assert_eq!(fates(&[package, projects, framework]), [Fate::Unsettled; 3]);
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

/// Our lists have every item and target of the stretch of the build that makes the
/// references and settles their clashes, as each installed SDK's files have it.
#[test]
fn the_lists_of_the_sdks_inputs_are_complete() {
    let root = std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT unset; run under `nix develop`");
    let names = |text: &str| -> Vec<String> {
        let names = text.split([';', ' ', '\r', '\n', '\t']);
        names.filter(|n| !n.is_empty()).map(str::to_owned).collect()
    };
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut reached: BTreeSet<String> = BTreeSet::new();
    let mut sdks = 0;
    for sdk in host_fs::read_dir(Path::new(&root).join("sdk")).unwrap() {
        let sdk = sdk.unwrap().path();
        let Ok(own) = host_fs::read_dir(sdk.join("Sdks/Microsoft.NET.Sdk/targets")) else {
            continue;
        };
        sdks += 1;
        let files: Vec<String> = own
            .map(|file| file.unwrap().path())
            .chain([sdk.join("Microsoft.Common.CurrentVersion.targets")])
            .filter(|file| file.extension().is_some_and(|e| e == "targets"))
            .map(|file| host_fs::read_to_string(file).unwrap())
            .collect();
        let documents: Vec<roxmltree::Document<'_>> = files
            .iter()
            .map(|text| roxmltree::Document::parse(text.trim_start_matches('\u{feff}')).unwrap())
            .collect();
        let targets: Vec<roxmltree::Node<'_, '_>> = documents
            .iter()
            .flat_map(|document| document.descendants())
            .filter(|node| node.tag_name().name() == "Target")
            .collect();
        let listed = |target: &roxmltree::Node<'_, '_>, attribute: &str| {
            target.attribute(attribute).map_or_else(Vec::new, names)
        };
        // Where the references are made, and what runs before, for or after that.
        let mut next = vec![
            "ResolveLockFileReferences".to_owned(),
            "ResolveTargetingPackAssets".to_owned(),
            "_HandlePackageFileConflicts".to_owned(),
        ];
        let mut here: BTreeSet<String> = BTreeSet::new();
        while let Some(name) = next.pop() {
            let named: Vec<_> = targets
                .iter()
                .filter(|target| target.attribute("Name") == Some(&name))
                .collect();
            if named.is_empty() || !here.insert(name.clone()) {
                continue;
            }
            for target in named {
                next.extend(listed(target, "DependsOnTargets"));
                for group in target.descendants() {
                    match group.tag_name().name() {
                        "ItemGroup" => used.extend(
                            group
                                .children()
                                .filter(roxmltree::Node::is_element)
                                .map(|item| item.tag_name().name().to_owned()),
                        ),
                        "Output" => {
                            used.extend(group.attribute("ItemName").map(str::to_owned));
                        }
                        _ => {}
                    }
                    let texts = group.attributes().map(|a| a.value()).chain(group.text());
                    for reference in texts.flat_map(|text| text.split("@(").skip(1)) {
                        let end = reference
                            .find(|c: char| !c.is_alphanumeric() && c != '_')
                            .unwrap_or(reference.len());
                        used.insert(reference[..end].to_owned());
                    }
                }
            }
            next.extend(
                targets
                    .iter()
                    .filter(|target| {
                        ["BeforeTargets", "AfterTargets"]
                            .iter()
                            .any(|hook| listed(target, hook).contains(&name))
                    })
                    .filter_map(|target| Some(target.attribute("Name")?.to_owned())),
            );
        }
        reached.extend(here);
    }
    assert!(sdks > 0, "no SDK");
    let of = |list: &[&str]| -> BTreeSet<String> { list.iter().map(|n| n.to_string()).collect() };
    assert_eq!(reached, of(sdk_inputs::TARGETS));
    assert_eq!(
        used,
        &of(sdk_inputs::ITEMS) | &of(sdk_inputs::OTHER_ITEMS),
        "sort each new name into `ITEMS` or `OTHER_ITEMS`"
    );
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
