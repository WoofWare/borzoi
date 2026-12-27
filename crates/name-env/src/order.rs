//! The order in which F# imports the references: `BuildFrameworkTcImports`,
//! CompilerImports.fs:2889. The primary assembly, then FSharp.Core, then the
//! other "system" assemblies, then the rest, each lot as the command line has
//! them.

use std::path::{Path, PathBuf};

fn stem(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}
/// `IsSystemAssembly`, CompilerConfig.fs:1509. `root`: the primary assembly's
/// directory, one of the target framework's (1200).
fn is_system(p: &Path, root: Option<&Path>) -> bool {
    let list = include_str!("system_assemblies.txt");
    let name = stem(p);
    list.lines().any(|l| l == name)
        || p.parent() == root
        || p.parent().is_some_and(|d| d.to_string_lossy().contains("Microsoft.NETCore.App.Ref"))
}
/// The `--targetprofile` that the F# SDK gives a project with these references
/// (Microsoft.FSharp.NetSdk.props).
pub fn profile(refs: &[PathBuf]) -> &'static str {
    let standard = refs.iter().any(|p| {
        let p = p.to_string_lossy().to_lowercase();
        p.contains("/netstandard.library/") || p.contains("/netstandard.library.ref/")
    });
    if standard { "netstandard" } else { "netcore" }
}
/// `refs` as F# imports them.
pub fn import_order(refs: &[PathBuf]) -> Vec<PathBuf> {
    let named = |n: &str| refs.iter().find(|p| stem(p).eq_ignore_ascii_case(n));
    let mut out: Vec<PathBuf> = Vec::new();
    let mut add = |p: &PathBuf| {
        // Importing an assembly again gives the one that is there.
        if !out.iter().any(|o| stem(o) == stem(p)) {
            out.push(p.clone());
        }
    };
    let primary = if profile(refs) == "netstandard" { "netstandard" } else { "System.Runtime" };
    let root = named(primary).and_then(|p| p.parent());
    named(primary).into_iter().for_each(&mut add);
    named("FSharp.Core").into_iter().for_each(&mut add);
    refs.iter().filter(|p| is_system(p, root)).for_each(&mut add);
    refs.iter().filter(|p| !is_system(p, root)).for_each(&mut add);
    out
}
