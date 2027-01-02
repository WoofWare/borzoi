//! The metadata of a `<Reference>`, which we give only if we know all of it
//! ([`AssemblyReference::metadata`](crate::AssemblyReference::metadata)).

use super::*;
use borzoi_verdict::Verdict;

/// The metadata that we give for the one `<Reference>` item that `body` writes.
fn metadata(body: &str) -> Option<Vec<(String, String)>> {
    let root = tempfile::tempdir().unwrap();
    let text = format!("<Project><ItemGroup>{body}</ItemGroup></Project>");
    let parsed = parse_file(&write_at(root.path(), "App.fsproj", &text));
    match parsed.assembly_references() {
        Verdict::Certain([item]) => Some(item.metadata.clone()?.into_iter().collect()),
        other => panic!("{body}: {other:?}"),
    }
}

#[test]
fn metadata_is_given_only_if_all_of_it_is_known() {
    let hint_path = ("hintpath", "/p/A.dll");
    for (rest, expected) in [
        ("", Some(vec![hint_path])),
        (
            "<private>false</private><Visible>x</Visible>",
            Some(vec![hint_path, ("private", "false"), ("visible", "x")]),
        ),
        // A package's, which we do read, and two that we don't.
        (
            "<Version>1</Version>",
            Some(vec![hint_path, ("version", "1")]),
        ),
        ("<SpecificVersion>false</SpecificVersion>", None),
        ("<Whatever>1</Whatever>", None),
        // We can't tell whether it has one, or its value.
        ("<Whatever Condition=\"$([X]::Y())\">1</Whatever>", None),
        ("<Private>$([X]::Y())</Private>", None),
        (
            "<HintPath Condition=\"$([X]::Y())\">/b.dll</HintPath>",
            None,
        ),
    ] {
        let expected = expected.map(|pairs| {
            let owned = |(name, value): (&str, &str)| (name.to_owned(), value.to_owned());
            pairs.into_iter().map(owned).collect::<Vec<_>>()
        });
        let item = format!("<Reference Include=\"A\" HINTPATH=\"/p/A.dll\">{rest}</Reference>");
        assert_eq!(metadata(&item), expected, "{rest}");
        // A copy has what its source has, and its own.
        let source = item.replace("Reference", "Mine");
        let copy = format!("{source}<Reference Include=\"@(Mine)\" />");
        assert_eq!(metadata(&copy), expected, "a copy: {rest}");
    }
    let own =
        "<Mine Include=\"A\" HintPath=\"/p/A.dll\" /><Reference Include=\"@(Mine)\" X=\"1\" />";
    assert_eq!(metadata(own), None);
    assert_eq!(metadata("<Reference Include=\"A\" />"), Some(Vec::new()));
}
