//! What a successful `buildMetadata` reports it compiled (protocol 0.5.0):
//! every project of the closure's project file, source documents,
//! additional files and analyzer config files that have a path, each with
//! the checksum of the bytes the sidecar used. The reference is each file's
//! own bytes on disk, hashed here: a reported checksum must be of them, a
//! source with a byte-order mark and a UTF-16 one included, whether the
//! sidecar emitted or served its cache.

use super::support::*;
use borzoi::csharp_sidecar::CompiledFile;

/// The fixture directory for `label`, fresh.
fn fresh_fixture(label: &str) -> PathBuf {
    let fixture = workspace_root().join(format!("target/csharp-sidecar-reported-{label}"));
    let _ = std::fs::remove_dir_all(&fixture);
    std::fs::create_dir_all(&fixture).expect("create the fixture root");
    fixture
}

/// Each reported file whose bytes on disk are not those its checksum is of.
fn mismatches(files: &[CompiledFile]) -> Vec<String> {
    files
        .iter()
        .filter(|file| {
            let bytes = crate::common::host_fs::read(&file.path)
                .unwrap_or_else(|e| panic!("read {}: {e}", file.path.display()));
            !file.checksum.is_checksum_of(&bytes)
        })
        .map(|file| format!("{} ({:?})", file.path.display(), file.checksum))
        .collect()
}

fn reported(files: &[CompiledFile], path: &Path) -> bool {
    files.iter().any(|file| file.path == path)
}

/// A library with one plain source, one with a byte-order mark and one in
/// UTF-16, an additional file and an `.editorconfig`: the response lists
/// each, and the project file, with the checksum
/// of its bytes; so is every other file it lists (the SDK's generated
/// sources under `obj`). A second call, served from the cache, lists the
/// same.
#[test]
fn a_library_reports_its_sources_and_project_file() {
    let dotnet = find_dotnet();
    let fixture = fresh_fixture("lib");
    let csproj = fixture.join("Lib.csproj");
    std::fs::write(
        &csproj,
        concat!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n",
            "  <PropertyGroup>\n",
            "    <TargetFramework>net10.0</TargetFramework>\n",
            "    <AssemblyName>ReportedLib</AssemblyName>\n",
            "  </PropertyGroup>\n",
            "  <ItemGroup>\n",
            "    <AdditionalFiles Include=\"extra.txt\" />\n",
            "  </ItemGroup>\n",
            "</Project>\n",
        ),
    )
    .expect("write Lib.csproj");
    let nonce = unique_nonce();
    let plain = fixture.join("Lib.cs");
    std::fs::write(
        &plain,
        format!("// nonce {nonce}\nnamespace Reported;\n\npublic sealed class Lib {{ }}\n"),
    )
    .expect("write Lib.cs");
    let bom = fixture.join("Bom.cs");
    std::fs::write(
        &bom,
        [
            b"\xEF\xBB\xBF".as_slice(),
            b"namespace Reported;\npublic sealed class Bom { }\n",
        ]
        .concat(),
    )
    .expect("write Bom.cs");
    let utf16 = fixture.join("Utf16.cs");
    let utf16_bytes: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(
            "namespace Reported;\n// caf\u{e9}\npublic sealed class Utf16 { }\n"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        )
        .collect();
    std::fs::write(&utf16, utf16_bytes).expect("write Utf16.cs");
    let additional = fixture.join("extra.txt");
    std::fs::write(&additional, "an additional file\n").expect("write extra.txt");
    let editorconfig = fixture.join(".editorconfig");
    std::fs::write(
        &editorconfig,
        "root = true\n\n[*.cs]\ndotnet_diagnostic.CA1000.severity = none\n",
    )
    .expect("write .editorconfig");

    let _fixture_lock = lock_fixture(&dotnet, &fixture);
    let mut handle = build_and_start(&dotnet);
    let project_tfms = project_tfms_for(&csproj);
    let first = handle
        .build_metadata(&csproj, "Debug", "net10.0", &project_tfms)
        .expect("the library builds");
    let second = handle
        .build_metadata(&csproj, "Debug", "net10.0", &project_tfms)
        .expect("the library builds again");
    handle.shutdown().expect("shutdown clean");

    assert!(!first.from_cache && second.from_cache);
    for path in [&csproj, &plain, &bom, &utf16, &additional, &editorconfig] {
        assert!(
            reported(&first.compiled_files, path),
            "{} is reported: {:?}",
            path.display(),
            first.compiled_files
        );
    }
    assert!(
        first
            .compiled_files
            .iter()
            .all(|file| file.project_path == csproj),
        "{:?}",
        first.compiled_files
    );
    assert_eq!(mismatches(&first.compiled_files), Vec::<String>::new());
    assert_eq!(
        second.compiled_files, first.compiled_files,
        "a cache hit reports the same files"
    );
}

/// A closure of two projects reports both projects' files, each under its
/// own project.
#[test]
fn a_closure_reports_every_projects_files() {
    let dotnet = find_dotnet();
    let fixture = fresh_fixture("closure");
    let (top, leaf_cs) = write_project_reference_fixture(&fixture, unique_nonce(), "reported");
    let leaf = leaf_cs.with_file_name("Leaf.csproj");

    let _fixture_lock = lock_fixture(&dotnet, top.parent().unwrap());
    let mut handle = build_and_start(&dotnet);
    let result = handle
        .build_metadata(&top, "Debug", "net10.0", &project_tfms_for(&top))
        .expect("the closure builds");
    handle.shutdown().expect("shutdown clean");

    for (project, file) in [
        (&top, top.clone()),
        (&top, top.with_file_name("Top.cs")),
        (&leaf, leaf.clone()),
        (&leaf, leaf_cs.clone()),
    ] {
        assert!(
            result
                .compiled_files
                .iter()
                .any(|reported| reported.project_path == *project && reported.path == file),
            "{} under {}: {:?}",
            file.display(),
            project.display(),
            result.compiled_files
        );
    }
    assert_eq!(mismatches(&result.compiled_files), Vec::<String>::new());
}

/// A `Compile` item naming a file that is not there: the sidecar still
/// emits (`tolerateErrors`), and reports the file with the checksum of the
/// text Roslyn compiles for a file it cannot load, which is what borzoi's
/// absent-file rule (`semantic::compiled_as_read`) accepts.
#[test]
fn a_missing_source_is_reported_with_the_text_roslyn_compiled_for_it() {
    let dotnet = find_dotnet();
    let fixture = fresh_fixture("missing");
    let csproj = fixture.join("Missing.csproj");
    std::fs::write(
        &csproj,
        concat!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n",
            "  <PropertyGroup>\n",
            "    <TargetFramework>net10.0</TargetFramework>\n",
            "    <AssemblyName>ReportedMissing</AssemblyName>\n",
            "    <EnableDefaultCompileItems>false</EnableDefaultCompileItems>\n",
            "  </PropertyGroup>\n",
            "  <ItemGroup>\n",
            "    <Compile Include=\"Present.cs\" />\n",
            "    <Compile Include=\"Gone.cs\" />\n",
            "  </ItemGroup>\n",
            "</Project>\n",
        ),
    )
    .expect("write Missing.csproj");
    std::fs::write(
        fixture.join("Present.cs"),
        format!(
            "// nonce {}\nnamespace Reported;\npublic sealed class Present {{ }}\n",
            unique_nonce()
        ),
    )
    .expect("write Present.cs");
    let _fixture_lock = lock_fixture(&dotnet, &fixture);
    let mut handle = build_and_start(&dotnet);
    let result = handle.build_metadata(&csproj, "Debug", "net10.0", &project_tfms_for(&csproj));
    handle.shutdown().expect("shutdown clean");
    let result = result.expect("the sidecar emits past a missing source");
    let gone = result
        .compiled_files
        .iter()
        .find(|file| file.path == fixture.join("Gone.cs"))
        .unwrap_or_else(|| {
            panic!(
                "the missing source is reported: {:?}",
                result.compiled_files
            )
        });
    assert!(
        matches!(gone.checksum, borzoi_assembly::pdb::SourceChecksum::Sha1(_))
            && gone.checksum.is_checksum_of(b"\xEF\xBB\xBF"),
        "a missing source is reported as the SHA-1 of a UTF-8 mark: {:?}",
        gone.checksum
    );
}
