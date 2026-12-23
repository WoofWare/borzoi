//! End-to-end smoke test for `src/fsproj` against a tiny in-tree fsproj.
//! The project is `<Project Sdk="Microsoft.NET.Sdk">`-style — phase 7a
//! defers SDK resolution, so we expect exactly one diagnostic (the
//! SDK shorthand, spanning the root element and nothing around it) and the
//! explicit Compile item, spelt exactly.
//! Larger corpus walks against vendored F# compiler fsproj live in
//! `tests/all/fsproj_corpus.rs`.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use borzoi_msbuild::{DiagnosticKind, ItemKind, parse_fsproj};

fn repo_root() -> PathBuf {
    // CARGO_MANIFEST_DIR is `crates/msbuild/`; `tools/` sits at the workspace
    // root, two directories up.
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/ parent")
        .parent()
        .expect("workspace root parent")
        .to_path_buf()
}

/// The byte range of the root `<Project>` element in `source`, start tag to
/// end tag, found by text: the fixture has one of each, and nothing but
/// whitespace before the start tag.
fn root_element_span(source: &str) -> std::ops::Range<usize> {
    const START: &str = "<Project";
    const END: &str = "</Project>";
    assert_eq!(source.matches(START).count(), 1, "one root start tag");
    assert_eq!(source.matches(END).count(), 1, "one root end tag");
    let start = source.find(START).unwrap();
    assert!(source[..start].trim().is_empty(), "{:?}", &source[..start]);
    start..source.find(END).unwrap() + END.len()
}

#[test]
fn fcs_dump_fsproj_extracts_single_program_fs() {
    let path = repo_root().join("tools/fcs-dump/fcs-dump.fsproj");
    let fixture =
        borzoi_msbuild::observed::host_fs::read_to_string(&path).expect("fcs-dump.fsproj exists");
    let root = root_element_span(&fixture);
    // The fixture as written starts with its root element and ends with it
    // and a line break. Whitespace before it moves the element off the first
    // byte, and a comment after it puts more than whitespace past its end tag,
    // so the span must be the element's own, not the text's.
    for (prefix, suffix) in [
        ("", ""),
        ("\n  \n", ""),
        ("", "<!-- after the root element -->\n"),
    ] {
        let source = format!("{prefix}{fixture}{suffix}");
        let project = parse_fsproj(
            &borzoi_msbuild::ProjectFile::buffer(&path, &source)
                .expect("a project path spelt as its full path"),
            &HashMap::new(),
            &HashMap::new(),
        )
        .expect("well-formed XML");

        // The fixture is SDK-style (`<Project Sdk="Microsoft.NET.Sdk">`),
        // so the pure parser (no SDK resolver) flags the SDK shorthand as
        // `SdkResolverAbsent`, on the root element, and reports the project as
        // partial. Everything else about the walk should
        // be clean: one explicit Compile, no other diagnostics.
        let kinds: Vec<&DiagnosticKind> = project.diagnostics.iter().map(|d| &d.kind).collect();
        assert_eq!(
            kinds,
            [&DiagnosticKind::SdkResolverAbsent {
                name: "Microsoft.NET.Sdk".to_string()
            }],
            "expected exactly the SDK shorthand diagnostic, got: {:?}",
            project.diagnostics
        );
        assert_eq!(
            project.diagnostics[0].span,
            root.start + prefix.len()..root.end + prefix.len(),
            "the SDK shorthand diagnostic spans the root element ({prefix:?}, {suffix:?})"
        );
        assert!(project.is_partial);

        // Spelt exactly: `Path` equality reads `Program.fs/` as `Program.fs`.
        let expected = repo_root().join("tools/fcs-dump/Program.fs");
        let compile = crate::common::walked_compile_items(&project);
        let actual: Vec<&OsStr> = compile.iter().map(|i| i.include.as_os_str()).collect();
        assert_eq!(actual, [expected.as_os_str()]);
        assert_eq!(compile[0].kind, ItemKind::Compile);
    }
}
