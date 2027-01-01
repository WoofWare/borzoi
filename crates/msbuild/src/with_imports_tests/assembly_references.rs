//! Where the DLL of a `<Reference>` is ([`AssemblyReference::hint_path`]), which we say
//! only if the item has nothing else that a build might go by.
//! `reference_items_msbuild_diff`, in the `borzoi` crate, holds that to real builds.

use super::*;
use borzoi_verdict::Verdict;

/// The `HintPath` that we give for the `<Reference>` items that `body` writes.
fn hint_paths(body: &str) -> Vec<Option<String>> {
    let root = tempfile::tempdir().unwrap();
    let text = format!("<Project><ItemGroup>{body}</ItemGroup></Project>");
    let parsed = parse_file(&write_at(root.path(), "App.fsproj", &text));
    match parsed.assembly_references() {
        Verdict::Certain(items) => items.iter().map(|item| item.hint_path.clone()).collect(),
        Verdict::Unknown(why) => panic!("{body}: {why:?}"),
    }
}

#[test]
fn a_hint_path_is_given_only_beside_what_is_harmless() {
    let path = Some("/p/A.dll".to_owned());
    for (rest, expected) in [
        ("", path.clone()),
        ("<private>false</private>", path.clone()),
        (
            "<Visible>x</Visible><CopyToOutputDirectory>y</CopyToOutputDirectory>",
            path,
        ),
        // One of ours, of a package's, and of nobody's.
        ("<SpecificVersion>false</SpecificVersion>", None),
        ("<Version>1</Version>", None),
        ("<Whatever>1</Whatever>", None),
        // We can't tell whether it has one, or its value.
        ("<Whatever Condition=\"$([X]::Y())\">1</Whatever>", None),
        ("<Private>$([X]::Y())</Private>", None),
        (
            "<HintPath Condition=\"$([X]::Y())\">/b.dll</HintPath>",
            None,
        ),
    ] {
        let item = format!("<Reference Include=\"A\" HINTPATH=\"/p/A.dll\">{rest}</Reference>");
        assert_eq!(hint_paths(&item), vec![expected.clone()], "{rest}");
        // A copy has what its source has, and its own.
        let source = item.replace("Reference", "Mine");
        let copy = format!("{source}<Reference Include=\"@(Mine)\" />");
        assert_eq!(hint_paths(&copy), vec![expected], "a copy: {rest}");
    }
    let own =
        "<Mine Include=\"A\" HintPath=\"/p/A.dll\" /><Reference Include=\"@(Mine)\" X=\"1\" />";
    assert_eq!(hint_paths(own), [None]);
    assert_eq!(hint_paths("<Reference Include=\"A\" />"), [None]);
}
