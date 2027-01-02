//! What the comparison with real builds doesn't reach: every way to be
//! unsettled, and which names count as one.

use proptest::prelude::*;

use super::*;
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
    docs: Docs,
}

fn fates(dlls: &[Dll]) -> Vec<Fate> {
    let refs: Vec<Reference<'_>> = dlls
        .iter()
        .map(|dll| {
            let manifest = dll.identity.as_ref().map(|identity| Manifest {
                identity,
                file_version: dll.file_version,
                contents: dll.contents,
                docs: dll.docs,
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
        docs: Docs::Missing,
    }
}

/// DLLs drawn from few enough names, files, versions and tokens that most of
/// them clash, and settled clashes are common. Some are copies of others.
fn references() -> impl Strategy<Value = Vec<Dll>> {
    let name = || prop_oneof![8 => Just("A"), 1 => Just("a"), 1 => Just("B")];
    let listed = (0u16..2, proptest::option::of(1u16..3));
    let origin = prop_oneof![
        3 => Just(PACKAGE),
        2 => Just(REPLACEABLE),
        2 => listed.prop_map(|(version, file)| pack(version, file.map(|v| [v, 0, 0, 0]))),
        2 => Just(ReferenceOrigin::Elsewhere),
    ];
    let token = prop_oneof![8 => Just(None), 1 => Just(Some(1))];
    let file_version = proptest::sample::select(vec![None, Some(1), Some(1), Some(2)]);
    let identity_drawn = (name(), 0u16..2, token, file_version);
    let docs = prop_oneof![
        4 => Just(Docs::Missing),
        3 => (0u128..2).prop_map(Docs::Present),
        1 => Just(Docs::Unknown),
    ];
    let one = (name(), identity_drawn, origin, (0u8..12, 0u8..4, docs));
    proptest::collection::vec(one, 1..5).prop_map(|drawn| {
        let mut dlls: Vec<Dll> = Vec::new();
        for (i, drawn) in drawn.into_iter().enumerate() {
            let (file, (name, version, token, file_version), origin, (unread, copy, docs)) = drawn;
            let mut new = Dll {
                docs,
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
/// can't decide and both reach the compiler.
fn task_keeps(dlls: &[Dll], a: usize, b: usize, build: Build) -> Option<usize> {
    let Build {
        replaced,
        turned,
        unknown,
    } = build;
    let pack = |i: usize| matches!(dlls[i].origin, ReferenceOrigin::TargetingPack { .. });
    let gone = |i: usize| dlls[i].origin == REPLACEABLE && replaced & (1 << i) != 0;
    if pack(a) && gone(b) {
        return Some(a);
    }
    if pack(b) && gone(a) {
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

proptest! {
    #![proptest_config(ProptestConfig::with_cases(3_000))]

    /// A clash is settled only if all of it is one file with one documentation, or
    /// it's two DLLs of which the SDK's task keeps the one that we use, whatever we
    /// don't know of the build.
    #[test]
    fn a_settled_clash_leaves_the_compiler_no_choice(dlls in references()) {
        let fates = fates(&dlls);
        for i in 0..dlls.len() {
            let clash = clash_of(&dlls, i);
            if clash == [i] || dlls[i].identity.is_none() {
                prop_assert_eq!(fates[i], Fate::Used);
                continue;
            }
            let unsettled = clash.iter().filter(|&&j| fates[j] == Fate::Unsettled).count();
            if unsettled > 0 {
                let read = clash.iter().filter(|&&j| dlls[j].identity.is_some()).count();
                prop_assert_eq!(unsettled, read);
                continue;
            }
            prop_assert!(clash.iter().all(|&j| dlls[j].identity.is_some()));
            let used: Vec<usize> =
                clash.iter().copied().filter(|&j| fates[j] == Fate::Used).collect();
            let &[used] = &used[..] else {
                panic!("{used:?} of {clash:?} used");
            };
            let documented: Vec<Docs> = clash
                .iter()
                .map(|&j| dlls[j].docs)
                .filter(|docs| *docs != Docs::Missing)
                .collect();
            let same_docs = documented.iter().all(|docs| *docs == dlls[used].docs)
                && !documented.contains(&Docs::Unknown);
            if same_docs && clash.iter().all(|&j| dlls[j].contents == dlls[used].contents) {
                continue;
            }
            let &[a, b] = &clash[..] else {
                panic!("settled {clash:?}");
            };
            let known = |j: usize| dlls[j].origin != ReferenceOrigin::Elsewhere;
            prop_assert!(known(a) && known(b));
            for replaced in 0..1 << dlls.len() {
                for unknown in 0..3 {
                    for turned in [false, true] {
                        let build = Build { replaced, turned, unknown };
                        prop_assert_eq!(task_keeps(&dlls, a, b, build), Some(used));
                    }
                }
            }
        }
    }
}

/// Each condition of the rule, broken alone.
#[test]
fn a_tie_is_broken_only_if_every_condition_holds() {
    let file = |file, dll| Dll {
        file_version: Some([file, 0, 0, 0]),
        ..dll
    };
    let new = |origin| dll("new", "X", "X", 1, None, origin);
    let (first, second) = (
        [Fate::Used, Fate::Superseded],
        [Fate::Superseded, Fate::Used],
    );
    let unsettled = [Fate::Unsettled; 2];
    let listed = |version| pack(version, Some([2, 0, 0, 0]));
    for (what, one, other, wanted) in [
        ("a pack's", listed(1), file(1, new(PACKAGE)), first),
        // `Accessibility.dll` says 4.0.0.0 of itself, and its pack says 10.0.0.0.
        ("the list counts", listed(1), file(2, new(PACKAGE)), first),
        ("a newer package", listed(1), file(3, new(PACKAGE)), second),
        (
            "replaceable",
            listed(1),
            file(3, new(REPLACEABLE)),
            unsettled,
        ),
        ("older", listed(1), file(2, new(REPLACEABLE)), first),
        ("no file version", pack(1, None), new(PACKAGE), unsettled),
        ("another version", listed(2), new(PACKAGE), unsettled),
        ("packages", PACKAGE, file(2, new(PACKAGE)), second),
        ("packages that tie", PACKAGE, new(PACKAGE), unsettled),
        (
            "a project's",
            ReferenceOrigin::Elsewhere,
            file(2, new(PACKAGE)),
            unsettled,
        ),
        (
            "a token",
            PACKAGE,
            file(2, dll("new", "X", "X", 1, Some(1), PACKAGE)),
            unsettled,
        ),
        (
            "a file name",
            PACKAGE,
            file(2, dll("new", "Y", "X", 1, None, PACKAGE)),
            unsettled,
        ),
        (
            "its case",
            PACKAGE,
            file(2, dll("new", "x", "X", 1, None, PACKAGE)),
            unsettled,
        ),
        (
            "a name",
            PACKAGE,
            file(2, dll("new", "X", "Y", 1, None, PACKAGE)),
            unsettled,
        ),
        (
            "higher",
            PACKAGE,
            file(2, dll("new", "X", "X", 2, None, PACKAGE)),
            unsettled,
        ),
        (
            "unknown",
            PACKAGE,
            Dll {
                file_version: None,
                ..new(PACKAGE)
            },
            unsettled,
        ),
    ] {
        let one = dll("old", "X", "X", 1, None, one);
        assert_eq!(fates(&[one.clone(), other.clone()]), wanted, "{what}");
        let turned = [wanted[1], wanted[0]];
        assert_eq!(fates(&[other, one]), turned, "{what}, turned round");
    }
    let three = [1, 2, 3].map(|v| file(v, dll(&v.to_string(), "X", "X", 1, None, PACKAGE)));
    assert_eq!(fates(&three), [Fate::Unsettled; 3]);
}

/// The SDK's rule holds only if we saw all that the build reads, and only packages
/// bring build code.
#[test]
fn a_build_of_ones_own_may_change_the_rule() {
    let folders = ["/fallback", "/packages"].map(PathBuf::from);
    let holds = |unseen, code: &[&str], references: &[&str], steering: &[&str]| {
        let files = |files: &[&str]| files.iter().map(PathBuf::from).collect();
        let outside = OutsideBuild {
            unseen,
            with_code: files(code),
            with_references: files(references),
            steering: files(steering),
        };
        outside.leaves_the_sdks_rule(&folders)
    };
    let standard = "/packages/netstandard.library/2.0.3/build/netstandard2.0/\
                    NETStandard.Library.targets";
    let package = "/packages/a/1.0.0/build/A.targets";
    assert!(holds(false, &[], &[], &[]));
    let packages = [package, "/fallback/b/1/build/B.targets", standard];
    assert!(holds(false, &packages, &[standard], &packages));
    assert!(!holds(true, &[], &[], &[]));
    assert!(!OutsideBuild::default().leaves_the_sdks_rule(&folders));
    for own in [
        "/src/A.fsproj",
        "/packages-of-mine/A.targets",
        "/packages/../A.targets",
    ] {
        assert!(!holds(false, &[package, own], &[], &[]), "{own}");
        assert!(!holds(false, &[], &[own], &[]), "{own}");
        assert!(!holds(false, &[], &[], &[package, own]), "{own}");
    }
    assert!(!holds(false, &[], &[package], &[]));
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
    assert_eq!(origin("none", "A.dll"), ReferenceOrigin::Elsewhere);
}

/// Copies of one file are as good as one, wherever they come from, if no two have
/// different documentation. We use the first that has any.
#[test]
fn copies_of_one_file_are_settled() {
    let copy = |folder: &str, origin, docs| Dll {
        contents: Some(1),
        docs,
        ..dll(folder, "X", "X", 1, None, origin)
    };
    let (used, dropped, unsettled) = (Fate::Used, Fate::Superseded, Fate::Unsettled);
    let (none, one, two) = (Docs::Missing, Docs::Present(1), Docs::Present(2));
    for (docs, wanted) in [
        ([none, none, none], [used, dropped, dropped]),
        ([none, one, one], [dropped, used, dropped]),
        ([one, none, none], [used, dropped, dropped]),
        ([one, none, two], [unsettled; 3]),
        ([none, none, Docs::Unknown], [unsettled; 3]),
    ] {
        let [a, b, c] = docs;
        let copies = [
            copy("a", PACKAGE, a),
            copy("b", ReferenceOrigin::Elsewhere, b),
            copy("c", ReferenceOrigin::Elsewhere, c),
        ];
        assert_eq!(fates(&copies), wanted, "{docs:?}");
        let [a, b, _] = copies.clone();
        let other = Dll {
            contents: Some(2),
            ..dll("d", "X", "X", 0, None, PACKAGE)
        };
        assert_eq!(fates(&[a, b, other]), [unsettled; 3], "{docs:?}");
    }
    // With other documentation they're two DLLs, and the SDK keeps the pack's.
    let listed = pack(1, Some([1, 0, 0, 0]));
    let two = [copy("a", PACKAGE, one), copy("b", listed, two)];
    assert_eq!(fates(&two), [dropped, used]);
}

/// The assets file can name the framework's pack as a package too.
#[test]
fn a_file_mentioned_twice_is_one_dll() {
    let framework = Dll {
        docs: Docs::Unknown,
        ..dll("pack", "X", "X", 1, None, pack(1, None))
    };
    let package = Dll {
        origin: REPLACEABLE,
        ..framework.clone()
    };
    let twice = [package.clone(), framework.clone()];
    assert_eq!(fates(&twice), [Fate::Used, Fate::Superseded]);
    let other = dll("new", "X", "X", 1, None, PACKAGE);
    assert_eq!(
        fates(&[package.clone(), framework, other]),
        [Fate::Unsettled; 3]
    );
    let unread = Dll {
        identity: None,
        ..package.clone()
    };
    assert_eq!(fates(&[package, unread]), [Fate::Unsettled, Fate::Used]);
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
}
