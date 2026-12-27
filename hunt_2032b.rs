//! Counterexample hunt (#2032, entry side): programs where the plan the env
//! makes for a C# node of the entry's graph names a closure holding a project
//! at a build the entry's real `net10.0` build does not compile against.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use borzoi_spawn::BoundedCommand;

use crate::producer_framework_msbuild_diff::{
    DOTNET_TIMEOUT, NET8, NET10, Sdk, dotnet_command, fixture_root, plans_from_graph,
    project_file, references, write, write_app,
};

/// [`crate::producer_framework_msbuild_diff::build_entries`], tolerant of a
/// failed build (the reference paths are written before compiling), and
/// recording `_ResolvedProjectReferencePaths` too. Returns, per app,
/// (`ReferencePath`, resolved project-reference outputs), from `root`.
fn build_entries_lenient(
    root: &Path,
    apps: &[PathBuf],
) -> Vec<(BTreeSet<String>, BTreeSet<String>)> {
    write(
        &root.join("Directory.Build.targets"),
        "<Project>\n  <Target Name=\"BorzoiReferencePath\" AfterTargets=\"ResolveAssemblyReferences\" \
         Condition=\"'$(MSBuildProjectName)' == 'App' And '$(TargetFramework)' == 'net10.0'\">\n    \
         <WriteLinesToFile File=\"$(MSBuildProjectDirectory)/reference-path.txt\" \
         Lines=\"@(ReferencePath)\" Overwrite=\"true\" />\n    \
         <WriteLinesToFile File=\"$(MSBuildProjectDirectory)/resolved-p2p.txt\" \
         Lines=\"@(_ResolvedProjectReferencePaths->'%(Identity)|%(OriginalItemSpec)')\" Overwrite=\"true\" />\n  \
         </Target>\n</Project>\n",
    );
    let solution = root.join("entries.slnx");
    let projects: String = apps
        .iter()
        .enumerate()
        .map(|(i, app)| {
            format!(
                "  <Folder Name=\"/e{i}/\">\n    <Project Path=\"{}\" />\n  </Folder>\n",
                app.strip_prefix(root).unwrap().display()
            )
        })
        .collect();
    write(&solution, &format!("<Solution>\n{projects}</Solution>\n"));
    let mut cmd = dotnet_command(root, Sdk::Ten);
    cmd.args(["restore", "-nologo", "-v:q"]).arg(&solution);
    let restored = BoundedCommand::new(cmd)
        .timeout(DOTNET_TIMEOUT)
        .run()
        .expect("`dotnet restore` runs");
    eprintln!(
        "[hunt] restore status {:?}\n{}",
        restored.status,
        String::from_utf8_lossy(&restored.stdout)
    );
    let traversal = root.join("entries.proj");
    let items: String = apps
        .iter()
        .map(|app| format!("    <Entry Include=\"{}\" />\n", app.display()))
        .collect();
    write(
        &traversal,
        &format!(
            "<Project>\n  <ItemGroup>\n{items}  </ItemGroup>\n  <Target Name=\"Build\">\n    \
             <MSBuild Projects=\"@(Entry)\" Targets=\"Build\" BuildInParallel=\"true\" \
             ContinueOnError=\"true\" />\n  </Target>\n</Project>\n"
        ),
    );
    let mut cmd = dotnet_command(root, Sdk::Ten);
    cmd.args(["msbuild", "-nologo", "-v:q", "-m", "-t:Build"])
        .arg(&traversal);
    let out = BoundedCommand::new(cmd)
        .timeout(DOTNET_TIMEOUT)
        .run()
        .expect("`dotnet msbuild` runs");
    eprintln!(
        "[hunt] build status {:?}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stdout)
    );
    let read = |app: &Path, name: &str| -> BTreeSet<String> {
        crate::common::host_fs::read_to_string(app.with_file_name(name))
            .unwrap_or_else(|_| panic!("{name} of {}", app.display()))
            .lines()
            .map(|line| {
                line.trim()
                    .replace(&format!("{}/", root.display()), "")
                    .to_string()
            })
            .filter(|l| !l.starts_with('/'))
            .collect()
    };
    apps.iter()
        .map(|app| (read(app, "reference-path.txt"), read(app, "resolved-p2p.txt")))
        .collect()
}

/// The entry-side cases: label, App's items, App's extra properties.
fn cases() -> Vec<(&'static str, String, &'static str)> {
    let deep = |metadata: &str| {
        format!("    <ProjectReference Include=\"../Deep/Deep.csproj\" {metadata} />\n")
    };
    let x = "    <ProjectReference Include=\"../X/X.csproj\" />\n".to_string();
    let fs = "    <ProjectReference Include=\"../Fs/Fs.fsproj\" />\n".to_string();
    let set_tfm = "SetTargetFramework=\"TargetFramework=net8.0\"";
    let build_only = "Condition=\"'$(ExcludeRestorePackageImports)' != 'true'\"";
    vec![
        // Two edges to one project, one plain, one the graph drops.
        (
            "dup-same-settfm",
            deep("") + &deep(set_tfm),
            "",
        ),
        (
            "dup-settfm-first",
            deep(set_tfm) + &deep(""),
            "",
        ),
        (
            "dup-spelt-settfm",
            deep("")
                + &format!(
                    "    <ProjectReference Include=\"../Deep/../Deep/Deep.csproj\" {set_tfm} />\n"
                ),
            "",
        ),
        (
            "dup-additional-release",
            deep("") + &deep("AdditionalProperties=\"Configuration=Release\""),
            "",
        ),
        (
            "dup-set-configuration",
            deep("") + &deep("SetConfiguration=\"Configuration=Release\""),
            "",
        ),
        (
            "dup-same-settfm-x",
            deep("") + &deep(set_tfm) + &x,
            "",
        ),
        // A dropped edge the restore never sees.
        (
            "buildonly-settfm-x",
            deep(&format!("{set_tfm} {build_only}")) + &x,
            "",
        ),
        (
            "buildonly-settfm-fs",
            deep(&format!("{set_tfm} {build_only}")) + &fs,
            "",
        ),
        (
            "buildonly-additional-x",
            deep(&format!(
                "AdditionalProperties=\"Configuration=Release\" {build_only}"
            )) + &x,
            "",
        ),
        (
            "buildonly-buildreference-false-x",
            deep(&format!("BuildReference=\"false\" {build_only}")) + &x,
            "",
        ),
        // ReferenceOutputAssembly="false": NuGet drops it, the graph too.
        (
            "roa-false-x",
            deep("ReferenceOutputAssembly=\"false\"") + &x,
            "",
        ),
        (
            "roa-false-settfm-x",
            deep(&format!("ReferenceOutputAssembly=\"false\" {set_tfm}")) + &x,
            "",
        ),
        (
            "roa-false-settfm-fs",
            deep(&format!("ReferenceOutputAssembly=\"false\" {set_tfm}")) + &fs,
            "",
        ),
        (
            "roa-false-analyzer-x",
            deep("ReferenceOutputAssembly=\"false\" OutputItemType=\"Analyzer\"") + &x,
            "",
        ),
        // Asset filters on the entry's own edge.
        (
            "exclude-compile-x",
            deep("ExcludeAssets=\"compile\"") + &x,
            "",
        ),
        (
            "include-runtime-x",
            deep("IncludeAssets=\"runtime\"") + &x,
            "",
        ),
        (
            "private-assets-all-x",
            deep("PrivateAssets=\"all\"") + &x,
            "",
        ),
        (
            "private-false-x",
            deep("Private=\"false\"") + &x,
            "",
        ),
        ("aliases-x", deep("Aliases=\"deep\"") + &x, ""),
        (
            "output-item-type-content-x",
            deep("OutputItemType=\"Content\"") + &x,
            "",
        ),
        // Edges the restore makes and the build does not.
        (
            "x-exclude-compile",
            "    <ProjectReference Include=\"../X/X.csproj\" ExcludeAssets=\"compile\" />\n"
                .to_string()
                + &deep(""),
            "",
        ),
        (
            "x-roa-false-deep",
            "    <ProjectReference Include=\"../X/X.csproj\" ReferenceOutputAssembly=\"false\" />\n"
                .to_string()
                + &deep(""),
            "",
        ),
        // The entry's transitive policy.
        (
            "disable-transitive-x-deep",
            x.clone() + &deep(""),
            "<DisableTransitiveProjectReferences>true</DisableTransitiveProjectReferences>",
        ),
        (
            "disable-transitive-x-fs",
            x.clone() + &fs,
            "<DisableTransitiveProjectReferences>true</DisableTransitiveProjectReferences>",
        ),
        (
            "disable-transitive-restore-only",
            x.clone(),
            "<DisableTransitiveProjectReferences Condition=\"'$(ExcludeRestorePackageImports)' != 'true'\">true</DisableTransitiveProjectReferences>",
        ),
    ]
}

#[test]
fn entry_side_hunt() {
    run_hunt("hunt-2032b", cases());
}

/// Write the shared projects and each case's App under one root, build them
/// all, and grade every named plan against App's `ReferencePath`.
fn run_hunt(name: &str, cases: Vec<(&'static str, String, &'static str)>) {
    let root = fixture_root(name, Sdk::Ten);
    write(
        &root.join("DeepV/DeepV.csproj"),
        &project_file(
            &[NET8, NET10],
            "",
        )
        .replacen(
            "</PropertyGroup>",
            "<Version Condition=\"'$(Configuration)' == 'Release'\">2.0.0</Version></PropertyGroup>",
            1,
        ),
    );
    write(
        &root.join("Deep/Deep.csproj"),
        &project_file(&[NET8, NET10], ""),
    );
    write(
        &root.join("X/X.csproj"),
        &project_file(&[NET10], &references(&["Deep"])),
    );
    write(&root.join("Fs/Fs.fs"), "module Fs\nlet y = 1\n");
    write(
        &root.join("Fs/Fs.fsproj"),
        &project_file(
            &[NET10],
            &format!(
                "    <Compile Include=\"Fs.fs\" />\n{}",
                references(&["Deep"])
            ),
        ),
    );
    let only: Option<String> = std::env::var("HUNT_ONLY").ok();
    let mut apps = Vec::new();
    let mut labels = Vec::new();
    for (label, items, props) in cases {
        if only.as_deref().is_some_and(|o| !label.contains(o)) {
            continue;
        }
        let app = root.join(label).join("App.fsproj");
        write_app(&app, &[NET10], &items);
        if !props.is_empty() {
            let text = crate::common::host_fs::read_to_string(&app).unwrap();
            write(
                &app,
                &text.replacen("</PropertyGroup>", &format!("{props}</PropertyGroup>"), 1),
            );
        }
        apps.push(app);
        labels.push(label);
    }
    let built = build_entries_lenient(&root, &apps);
    let mut wrong = Vec::new();
    for ((label, app), (compiled, resolved)) in labels.iter().zip(&apps).zip(&built) {
        let plans = plans_from_graph(app, "net10.0");
        let mut bad = Vec::new();
        for (name, planned) in &plans {
            let Ok((_, closure)) = planned else { continue };
            for (project, build) in closure {
                let dll = format!("{project}/bin/Debug/{build}/{project}.dll");
                if !compiled.contains(&dll) {
                    bad.push(format!("{name}'s plan holds {dll}"));
                }
            }
        }
        eprintln!(
            "[hunt] {label}\n  ReferencePath (in root): {compiled:?}\n  resolved P2P: {resolved:?}\n  \
             plans: {plans:?}\n  verdict: {}",
            if bad.is_empty() {
                "sound".to_string()
            } else {
                format!("WRONG: {bad:?}")
            }
        );
        if !bad.is_empty() {
            wrong.push(format!("{label}: {bad:?}"));
        }
    }
    if std::env::var_os("HUNT_KEEP").is_none() {
        let _ = std::fs::remove_dir_all(&root);
    }
    assert!(wrong.is_empty(), "WRONG rows:\n{}", wrong.join("\n"));
}

/// The second batch: `Properties` item metadata, the entry's referring
/// framework, and configuration twins whose versions differ.
fn cases_2() -> Vec<(&'static str, String, &'static str)> {
    let to = |name: &str, metadata: &str| {
        format!("    <ProjectReference Include=\"../{name}/{name}.csproj\" {metadata} />\n")
    };
    vec![
        ("props-tfm", to("Deep", "Properties=\"TargetFramework=net8.0\""), ""),
        ("props-config", to("Deep", "Properties=\"Configuration=Release\""), ""),
        ("props-config-x", to("X", "Properties=\"Configuration=Release\""), ""),
        (
            "additional-tfm",
            to("Deep", "AdditionalProperties=\"TargetFramework=net8.0\""),
            "",
        ),
        (
            "dup-additional-tfm",
            to("Deep", "") + &to("Deep", "AdditionalProperties=\"TargetFramework=net8.0\""),
            "",
        ),
        (
            "dup-set-configuration-first",
            to("Deep", "SetConfiguration=\"Configuration=Release\"") + &to("Deep", ""),
            "",
        ),
        (
            "dup-set-configuration-versioned",
            to("DeepV", "") + &to("DeepV", "SetConfiguration=\"Configuration=Release\""),
            "",
        ),
        (
            "dup-set-configuration-x",
            to("Deep", "") + &to("Deep", "SetConfiguration=\"Configuration=Release\"") + &to("X", ""),
            "",
        ),
        (
            "x-dup-set-configuration",
            to("X", "") + &to("X", "SetConfiguration=\"Configuration=Release\""),
            "",
        ),
        (
            "referring-tfm",
            to("Deep", ""),
            "<ReferringTargetFrameworkForProjectReferences>.NETCoreApp,Version=v8.0</ReferringTargetFrameworkForProjectReferences>",
        ),
        (
            "nuget-target-moniker",
            to("Deep", ""),
            "<NuGetTargetMoniker>.NETCoreApp,Version=v8.0</NuGetTargetMoniker>",
        ),
    ]
}

#[test]
fn entry_side_hunt_2() {
    run_hunt("hunt-2032b-2", cases_2());
}

/// Only the rows found WRONG, each App alone in the solution build.
fn wrong_cases() -> Vec<(&'static str, String, &'static str)> {
    let to = |name: &str, metadata: &str| {
        format!("    <ProjectReference Include=\"../{name}/{name}.csproj\" {metadata} />\n")
    };
    vec![
        ("props-tfm", to("Deep", "Properties=\"TargetFramework=net8.0\""), ""),
        ("props-config", to("Deep", "Properties=\"Configuration=Release\""), ""),
        ("props-config-x", to("X", "Properties=\"Configuration=Release\""), ""),
        (
            "referring-tfm",
            to("Deep", ""),
            "<ReferringTargetFrameworkForProjectReferences>.NETCoreApp,Version=v8.0</ReferringTargetFrameworkForProjectReferences>",
        ),
        (
            "nuget-target-moniker",
            to("Deep", ""),
            "<NuGetTargetMoniker>.NETCoreApp,Version=v8.0</NuGetTargetMoniker>",
        ),
        (
            "dup-additional-tfm",
            to("Deep", "") + &to("Deep", "AdditionalProperties=\"TargetFramework=net8.0\""),
            "",
        ),
        (
            "dup-additional-release",
            to("Deep", "") + &to("Deep", "AdditionalProperties=\"Configuration=Release\""),
            "",
        ),
        (
            "dup-set-configuration",
            to("Deep", "") + &to("Deep", "SetConfiguration=\"Configuration=Release\""),
            "",
        ),
        (
            "x-dup-set-configuration",
            to("X", "") + &to("X", "SetConfiguration=\"Configuration=Release\""),
            "",
        ),
    ]
}

#[test]
fn entry_side_wrong_rows() {
    let only = std::env::var("HUNT_ONLY").ok();
    for case in wrong_cases() {
        if only.as_deref().is_some_and(|o| o != case.0) {
            continue;
        }
        // Each row alone, so no other App's build shares its Deep builds.
        let label = case.0;
        let result = std::panic::catch_unwind(|| run_hunt(&format!("hunt-w-{label}"), vec![case]));
        eprintln!("[hunt-row] {label}: {}", if result.is_err() { "WRONG" } else { "sound" });
    }
}
