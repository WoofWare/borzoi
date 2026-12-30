//! Collect property expressions and conditions from the SDK's `.props`
//! and `.targets` files. Two tests use the same inputs so we can compare
//! how often Borzoi agrees with MSBuild and why it sometimes can't answer.

use borzoi_msbuild::observed::host_fs;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Sample project properties to supply to both evaluators. For example,
/// setting `TargetFramework` lets us compare calls to its string methods.
///
/// MSBuild refuses to set reserved properties such as `MSBuildProjectDirectory`.
/// Leave them out here. `sdk_chain_decline_attribution` checks separately
/// how many more expressions Borzoi could evaluate if it knew their values.
pub fn seeded_props() -> Vec<(String, String)> {
    [
        ("TargetFramework", "net10.0"),
        ("TargetFrameworks", "net10.0;net9.0"),
        ("TargetFrameworkIdentifier", ".NETCoreApp"),
        ("TargetFrameworkVersion", "v10.0"),
        ("Configuration", "Debug"),
        ("Platform", "AnyCPU"),
        ("BaseIntermediateOutputPath", "obj/"),
        ("MSBuildProjectExtensionsPath", "/repo/proj/obj/"),
        ("OutputPath", "bin/Debug/net10.0/"),
        ("NetCoreRoot", "/usr/share/dotnet/"),
        ("BundledNETCoreAppPackageVersion", "10.0.3"),
        ("RuntimeIdentifier", "osx-arm64"),
        ("LangVersion", "latest"),
        ("AssemblyName", "Demo"),
        ("Version", "1.2.3"),
        ("VersionPrefix", "1.2.3"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

/// Find the SDK under `$DOTNET_ROOT/sdk`. If there are several version
/// directories, use the last one in lexicographic order.
pub fn sdk_dir() -> PathBuf {
    let root = std::env::var_os("DOTNET_ROOT")
        .map(PathBuf::from)
        .expect("DOTNET_ROOT is not set; run under nix develop");
    let sdk = root.join("sdk");
    let mut versions: Vec<PathBuf> = host_fs::read_dir(&sdk)
        .unwrap_or_else(|e| panic!("read {}: {e}", sdk.display()))
        .map(|e| {
            e.unwrap_or_else(|e| panic!("entry under {}: {e}", sdk.display()))
                .path()
        })
        .filter(|p| {
            host_fs::metadata(p)
                .unwrap_or_else(|e| panic!("stat {}: {e}", p.display()))
                .is_dir()
        })
        .collect();
    versions.sort();
    versions
        .pop()
        .unwrap_or_else(|| panic!("no SDK under {}", sdk.display()))
}

fn walk_msbuild_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = host_fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| panic!("entry under {}: {e}", dir.display()));
        let path = entry.path();
        // Only regular files and directories belong to the corpus. Following
        // links inside the selected SDK can take the walk outside it or cycle.
        let kind = entry
            .file_type()
            .unwrap_or_else(|e| panic!("file type of {}: {e}", path.display()));
        if kind.is_dir() {
            walk_msbuild_files(&path, out);
        } else if kind.is_file() {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if matches!(ext, "props" | "targets") {
                out.push(path);
            }
        }
    }
}

/// Find the closing parenthesis of the `$(…)` expression at `start`.
/// Ignore quoted parentheses and allow nested expressions.
fn dollar_extent(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 2;
    let mut delim: Option<u8> = None;
    let mut depth = 1usize;
    while i < bytes.len() {
        let b = bytes[i];
        match delim {
            Some(d) => {
                if b == d {
                    delim = None;
                }
            }
            None => match b {
                b'\'' | b'`' | b'"' => delim = Some(b),
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    None
}

/// Collect top-level property expressions that might call a function
/// or access a member. Skip expressions that refer to items or metadata.
fn extract_call_expressions(text: &str, out: &mut BTreeSet<String>) {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b'$'
            && bytes[i + 1] == b'('
            && let Some(close) = dollar_extent(bytes, i)
        {
            let whole = &text[i..=close];
            let inner = &text[i + 2..close];
            // Item-language operands (`@(…)`, `%(…)`) are a different,
            // item-typed language `substitute` passes through untouched;
            // out of scope for the property differential (plan D1).
            let interesting = inner.contains("::") || inner.contains('.');
            if interesting && !whole.contains("@(") && !whole.contains("%(") {
                out.insert(whole.to_string());
            }
            i = close + 1;
            continue;
        }
        i += 1;
    }
}

/// Collect regular `.props` and `.targets` files below `dir` without
/// following links inside it. Panic if we find at most 100 files, since
/// that suggests we missed part of the SDK.
pub fn msbuild_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk_msbuild_files(dir, &mut out);
    assert!(
        out.len() > 100,
        "expected the SDK's props/targets chain under {}, found {}",
        dir.display(),
        out.len()
    );
    out
}

/// Collect `Condition` values without item or metadata references.
fn extract_conditions(doc: &roxmltree::Document<'_>, out: &mut BTreeSet<String>) {
    // MSBuild sees decoded XML. For example, it compares with `>` where the file says `&gt;`.
    for node in doc.descendants() {
        if let Some(cond) = borzoi_msbuild::document::attribute(node, "Condition")
            && !cond.contains("@(")
            && !cond.contains("%(")
        {
            out.insert(cond.to_string());
        }
    }
}

/// Read the full text of an SDK file. A read error fails the test.
pub fn read_sdk_file(file: &Path) -> String {
    host_fs::read_to_string(file).unwrap_or_else(|e| panic!("read {}: {e}", file.display()))
}

/// Parse `text` as XML and name `file` in the panic if parsing fails.
pub fn parse_sdk_file<'a>(file: &Path, text: &'a str) -> roxmltree::Document<'a> {
    borzoi_msbuild::document::parse(text)
        .unwrap_or_else(|e| panic!("parse {}: {e}", file.display()))
}

/// Return the distinct property expressions and conditions, in that order.
/// Every file must be readable and contain valid XML, even if it contributes
/// no expressions.
pub fn sdk_expressions(files: &[PathBuf]) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut expressions = BTreeSet::new();
    let mut conditions = BTreeSet::new();
    for file in files {
        let text = read_sdk_file(file);
        let doc = parse_sdk_file(file, &text);
        extract_call_expressions(&text, &mut expressions);
        extract_conditions(&doc, &mut conditions);
    }
    (expressions, conditions)
}
