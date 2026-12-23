//! Differential: our [`path_fixup_worlds`] brackets MSBuild's unix path fixup.
//!
//! Stage P0 of `docs/msbuild-unix-path-fixup-plan.md`. MSBuild's
//! `MaybeAdjustFilePath` rewrites a backslash-bearing property value `\`→`/` iff
//! its first segment exists as a directory relative to the process's working
//! directory — cwd-dependent, so the value it commits is one of exactly two.
//!
//! This test proves the bracketing: for a value the fixup is eligible on,
//! `path_fixup_worlds` returns the rewrite, and **whatever MSBuild commits — run
//! from a directory where the first segment exists, and from one where it does
//! not — is one of `{value, rewrite}`**. For an ineligible value, MSBuild
//! commits the value verbatim from either directory.
//!
//! These corners spawn `dotnet msbuild` themselves, from directories they
//! choose: the fixup's base directory is the *process cwd*. The resident oracle
//! moves its cwd to each project's own folder
//! ([`the_resident_oracle_evaluates_each_project_from_its_own_folder`]), which
//! is the one start its differentials are held to.

use crate::common;

use std::path::Path;
use std::time::Duration;

use borzoi_msbuild::test_support::{PropertyMap, path_fixup_worlds, substitute};
use borzoi_oracle_harness::BoundedCommand;

const MSBUILD_TIMEOUT: Duration = Duration::from_secs(120);

/// Evaluate `<P>{body}</P>` with `dotnet msbuild` run **from** `cwd`, and return
/// P's committed value. The project lives in `cwd`, so the property-value fixup's
/// base directory (the process cwd) is `cwd`.
fn eval_property_in(cwd: &Path, body: &str) -> String {
    let proj = cwd.join("Fixup.proj");
    std::fs::write(
        &proj,
        format!("<Project><PropertyGroup><P>{body}</P></PropertyGroup></Project>\n"),
    )
    .expect("write project");

    let mut cmd = std::process::Command::new("dotnet");
    cmd.current_dir(cwd);
    cmd.env_clear();
    for var in ["PATH", "HOME", "TMPDIR"] {
        if let Ok(value) = std::env::var(var) {
            cmd.env(var, value);
        }
    }
    for (key, value) in std::env::vars() {
        if key.starts_with("DOTNET_") || key.starts_with("NUGET_") {
            cmd.env(key, value);
        }
    }
    cmd.args(["msbuild", "Fixup.proj", "-getProperty:P"]);
    let out = BoundedCommand::new(cmd)
        .timeout(MSBUILD_TIMEOUT)
        .run_ok(format_args!("dotnet msbuild in {}", cwd.display()));
    // `-getProperty` prints the bare value plus a trailing newline.
    String::from_utf8(out.stdout)
        .expect("utf8")
        .trim_end_matches(['\r', '\n'])
        .to_string()
}

/// The first `\`/`/`-delimited segment of `value` (after `\`→`/`), the directory
/// MSBuild's `LooksLikeUnixFilePath` probes. `None` if there isn't one.
fn first_segment(value: &str) -> Option<String> {
    let converted = value.replace('\\', "/");
    let seg = converted.split('/').next().unwrap_or("");
    (!seg.is_empty()).then(|| seg.to_string())
}

/// Run one case: assert MSBuild's committed value from a first-segment-present
/// cwd and a first-segment-absent cwd both lie in our bracket `{value, worlds}`.
#[track_caller]
fn check(body: &str) {
    let worlds = path_fixup_worlds(body);
    let bracket: Vec<&str> = match &worlds {
        Some(rewrite) => vec![body, rewrite],
        None => vec![body],
    };

    // A directory where the value's first segment exists as a subdirectory.
    let hit = tempfile::TempDir::new().unwrap();
    if let Some(seg) = first_segment(body) {
        // Skip a leading-empty segment (absolute `/…`, probed cwd-independently).
        if !seg.is_empty() {
            std::fs::create_dir_all(hit.path().join(&seg)).unwrap();
        }
    }
    // A directory where it does not.
    let miss = tempfile::TempDir::new().unwrap();

    for cwd in [hit.path(), miss.path()] {
        let theirs = eval_property_in(cwd, body);
        assert!(
            bracket.contains(&theirs.as_str()),
            "MSBuild committed {theirs:?} for body {body:?}, outside our bracket \
             {bracket:?} (worlds = {worlds:?})"
        );
    }
    // Not required for correctness, but a healthy harness should actually see the
    // fixup fire on an eligible value from the hit directory — otherwise the
    // bracketing is never exercised on its interesting side.
    if let Some(rewrite) = &worlds {
        let hit_value = eval_property_in(hit.path(), body);
        assert_eq!(
            &hit_value, rewrite,
            "the fixup should have fired for {body:?} in a directory containing its \
             first segment"
        );
    }
}

#[test]
fn worlds_brackets_msbuild_from_both_cwds() {
    // Eligible: a relative backslash path — the two worlds are raw and rewrite,
    // and MSBuild picks by whether the first segment exists.
    check("obj\\Debug\\");
    check("sub\\deep\\file.fs");
    check("a\\\\b\\c"); // collapsing slashes
    // Ineligible: no ambiguity, MSBuild commits the value from either cwd.
    // (`worlds` runs on the *post-expansion* value, so a `$(…)`-prefixed literal
    // — where MSBuild would still leave the reference — is covered by the unit
    // tests; here every body is already a plain value.)
    check("obj/Debug/");
    check("plain");
}

/// The path-fixup keystone (`docs/msbuild-unix-path-fixup-plan.md` P3):
/// whenever *our* evaluator commits a `[System.IO.Path]::Combine` /
/// `IsPathRooted` expression that carries a backslash, the value MSBuild
/// commits — run from a directory that contains the first segment **and** one
/// that does not — must be byte-identical. This is the two-cwd,
/// `dotnet msbuild`-authoritative form of the `property_expr_diff` corners: it
/// pins that these commits are genuinely cwd-independent (unlike a bare literal
/// value, whose fixup is cwd-probed and which we therefore never commit).
#[track_caller]
fn check_expr_cwd_independent(body: &str) {
    let (ours, issues) = substitute(body, &PropertyMap::new());
    if !issues.is_empty() {
        // We declined — no claim, nothing to bracket. (Certain-implies-exact.)
        return;
    }
    // `a` exists in one cwd, not the other — the only lever the fixup's probe
    // has — so agreement across both proves the commit does not depend on it.
    let with_a = tempfile::TempDir::new().unwrap();
    std::fs::create_dir_all(with_a.path().join("a")).unwrap();
    let without_a = tempfile::TempDir::new().unwrap();
    for cwd in [with_a.path(), without_a.path()] {
        let theirs = eval_property_in(cwd, body);
        assert_eq!(
            theirs,
            ours,
            "we committed {ours:?} for {body:?}, but MSBuild (run from {}) committed {theirs:?}",
            cwd.display()
        );
    }
}

#[test]
#[cfg(not(windows))]
fn path_functions_commit_backslash_cwd_independently() {
    // `Combine` converts a *live* backslash unconditionally (result never
    // carries one), so these commit the slash form from either cwd.
    check_expr_cwd_independent("$([System.IO.Path]::Combine('a\\b','c'))");
    check_expr_cwd_independent("$([System.IO.Path]::Combine('/repo/proj','obj\\'))");
    check_expr_cwd_independent("$([System.IO.Path]::Combine('nope','x\\y'))");
    // An *escaped* backslash survives the fixup, so `combine_path` would diverge
    // — we decline it (the helper returns early on our issues).
    check_expr_cwd_independent("$([System.IO.Path]::Combine('a%5cb','c'))");
    // `IsPathRooted` commits every non-leading backslash (rootedness unchanged),
    // declines a leading one (live-vs-escaped split).
    check_expr_cwd_independent("$([System.IO.Path]::IsPathRooted('obj\\'))");
    check_expr_cwd_independent("$([System.IO.Path]::IsPathRooted('a\\b'))");
    check_expr_cwd_independent("$([System.IO.Path]::IsPathRooted('C:\\a'))");
    check_expr_cwd_independent("$([System.IO.Path]::IsPathRooted('\\a'))");
    // Other path functions convert their arguments' backslashes too, and a
    // string function's result meets the cwd-probed whole-value pass: each
    // either commits the one value MSBuild gives from both cwds, or declines.
    check_expr_cwd_independent("$([System.IO.Path]::GetDirectoryName('a\\x'))");
    check_expr_cwd_independent("$([System.IO.Path]::GetFileName('a\\x'))");
    check_expr_cwd_independent("$([System.IO.Path]::GetExtension('a\\x.fs'))");
    check_expr_cwd_independent("$([System.IO.Path]::GetFileNameWithoutExtension('a\\x.fs'))");
    check_expr_cwd_independent("$([System.IO.Path]::GetFullPath('/r/a\\x'))");
    check_expr_cwd_independent("$([MSBuild]::NormalizePath('/r/a\\x'))");
    check_expr_cwd_independent("$([MSBuild]::NormalizeDirectory('/r/a\\x'))");
    check_expr_cwd_independent("$([MSBuild]::NormalizeDirectory('/r', 'a\\x\\'))");
    // An escaped backslash is one component's character while `..` and `.`
    // resolve, and a separator only after.
    for function in ["NormalizeDirectory", "NormalizePath"] {
        for args in [
            "'/r','a%5cb/..'",
            "'/r','a%5cb','..'",
            "'/r/a%5c.'",
            "'/r/a%5c/b'",
        ] {
            check_expr_cwd_independent(&format!("$([MSBuild]::{function}({args}))"));
        }
    }
    check_expr_cwd_independent("$([System.String]::Concat('a\\','x'))");
    check_expr_cwd_independent("$([System.String]::Copy('a\\x'))");
    check_expr_cwd_independent("$('a\\x'.Length)");
}

/// The one shape we must **not** commit: a `$(…)`-spliced value with a backslash
/// adjacent to another separator. MSBuild's splice fixup collapses the run
/// gated on the first segment existing, so the result is genuinely cwd-dependent
/// — proven here — and `combine_path` (no collapse) would commit a single wrong
/// value. So our evaluator declines it; this test pins both that MSBuild really
/// diverges by cwd and that we make no claim.
#[test]
#[cfg(not(windows))]
fn combine_declines_a_cwd_dependent_spliced_separator_run() {
    // Write `<P>` into the project so the splice happens there, then read the
    // Combine result from a given cwd.
    fn eval_combine_of_p(cwd: &Path, pval: &str) -> String {
        let proj = cwd.join("Run.proj");
        std::fs::write(
            &proj,
            format!(
                "<Project><PropertyGroup><P>{pval}</P>\
                 <C>$([System.IO.Path]::Combine('$(P)','c'))</C></PropertyGroup></Project>\n"
            ),
        )
        .unwrap();
        let mut cmd = std::process::Command::new("dotnet");
        cmd.current_dir(cwd);
        cmd.env_clear();
        for var in ["PATH", "HOME", "TMPDIR"] {
            if let Ok(value) = std::env::var(var) {
                cmd.env(var, value);
            }
        }
        for (key, value) in std::env::vars() {
            if key.starts_with("DOTNET_") || key.starts_with("NUGET_") {
                cmd.env(key, value);
            }
        }
        cmd.args(["msbuild", "Run.proj", "-getProperty:C"]);
        let out = BoundedCommand::new(cmd)
            .timeout(MSBUILD_TIMEOUT)
            .run_ok(format_args!("dotnet msbuild in {}", cwd.display()));
        String::from_utf8(out.stdout)
            .expect("utf8")
            .trim_end_matches(['\r', '\n'])
            .to_string()
    }

    // Two shapes: a run *adjacent* to the backslash (`a\/b`) and one *elsewhere*
    // in the value (`a//b\c`) — MSBuild's fixup collapses every run, so both are
    // cwd-dependent and both must decline.
    for pval in ["a\\/b", "a//b\\c"] {
        let body = "$([System.IO.Path]::Combine('$(P)','c'))";
        let mut props = PropertyMap::new();
        props.insert("P", pval);
        let (_ours, issues) = substitute(body, &props);
        assert!(
            !issues.is_empty(),
            "a cwd-dependent spliced separator run ({pval:?}) must decline, but we committed"
        );

        let with_a = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(with_a.path().join("a")).unwrap();
        let without_a = tempfile::TempDir::new().unwrap();
        assert_ne!(
            eval_combine_of_p(with_a.path(), pval),
            eval_combine_of_p(without_a.path(), pval),
            "expected the spliced separator run {pval:?} to be cwd-dependent in MSBuild"
        );
    }
}

/// Evaluate `props` (name, body) in one project with `dotnet msbuild` run from
/// `cwd`, after `dirs` are created there, and return each property's value
/// with `cwd` spelled `<cwd>`.
fn eval_properties_in(cwd: &Path, dirs: &[&str], props: &[(&str, &str)]) -> Vec<String> {
    for dir in dirs {
        std::fs::create_dir_all(cwd.join(dir)).unwrap();
    }
    let mut xml = String::from("<Project><PropertyGroup><Empty></Empty><R>obj\\</R>");
    for (name, body) in props {
        xml.push_str(&format!("<{name}>{body}</{name}>"));
    }
    xml.push_str("</PropertyGroup></Project>\n");
    std::fs::write(cwd.join("Collapse.proj"), xml).unwrap();
    let names: Vec<&str> = props.iter().map(|(name, _)| *name).collect();
    let mut cmd = std::process::Command::new("dotnet");
    cmd.current_dir(cwd);
    common::scrub_oracle_env(&mut cmd);
    cmd.args(["msbuild", "Collapse.proj"]);
    cmd.arg(format!("-getProperty:{}", names.join(",")));
    let out = BoundedCommand::new(cmd)
        .timeout(MSBUILD_TIMEOUT)
        .run_ok(format_args!("dotnet msbuild in {}", cwd.display()));
    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("-getProperty prints JSON for several names");
    let cwd = cwd.to_string_lossy();
    names
        .iter()
        .map(|name| {
            json["Properties"][name]
                .as_str()
                .expect("each property is reported")
                .replace(cwd.as_ref(), "<cwd>")
        })
        .collect()
}

/// The collapse rule of `docs/msbuild-unix-path-fixup-plan.md` (#78), pinned
/// against the installed SDK's MSBuild rather than read from source (GitHub's
/// `main` no longer matches it).
///
/// A property value meets `MaybeAdjustFilePath` **twice**: each literal piece
/// as the value is built, and then the whole expanded value. Each pass converts
/// iff the first segment of what it sees exists as a directory under the
/// process's working directory. A splice carries the value its property
/// stored (already through both passes where it was written).
///
/// `System.IO.Path` functions and `[MSBuild]::NormalizePath` convert their
/// arguments' backslashes whatever the working directory, so their results do
/// not depend on it: that is why a `Combine` result collapses to one value even
/// under a missing root. Other functions (`String.Concat`, `String.Copy`, a
/// `Replace` on a splice) return text that the whole-value pass then probes.
#[test]
#[cfg(not(windows))]
fn the_fixup_collapse_rule_is_pinned() {
    // (property, body, from a cwd holding `obj x nope c a`, from an empty cwd,
    // from a cwd holding only `b xobj q`)
    let table: &[(&str, &str, &str, &str, &str)] = &[
        ("L1", "obj\\", "obj/", "obj\\", "obj\\"),
        (
            "L2",
            "/definitely-missing/proj/obj\\",
            "/definitely-missing/proj/obj\\",
            "/definitely-missing/proj/obj\\",
            "/definitely-missing/proj/obj\\",
        ),
        (
            "L3",
            "$(MSBuildProjectDirectory)\\obj\\",
            "<cwd>/obj/",
            "<cwd>/obj/",
            "<cwd>/obj/",
        ),
        (
            "C1",
            "$([System.IO.Path]::Combine('/definitely-missing/proj','obj\\'))",
            "/definitely-missing/proj/obj/",
            "/definitely-missing/proj/obj/",
            "/definitely-missing/proj/obj/",
        ),
        (
            "C2",
            "$([System.IO.Path]::Combine('nope','obj\\'))",
            "nope/obj/",
            "nope/obj/",
            "nope/obj/",
        ),
        (
            "C4",
            "$([System.IO.Path]::Combine('$(R)','c'))",
            "obj/c",
            "obj/c",
            "obj/c",
        ),
        (
            "D1",
            "$([System.IO.Path]::GetDirectoryName('obj\\x'))",
            "obj",
            "obj",
            "obj",
        ),
        (
            "D2",
            "$([System.IO.Path]::GetFullPath('obj\\'))",
            "<cwd>/obj/",
            "<cwd>/obj/",
            "<cwd>/obj/",
        ),
        (
            "D3",
            "$([MSBuild]::NormalizePath('obj\\'))",
            "<cwd>/obj/",
            "<cwd>/obj/",
            "<cwd>/obj/",
        ),
        (
            "F1",
            "$([System.String]::Concat('obj\\','x'))",
            "obj/x",
            "obj\\x",
            "obj\\x",
        ),
        (
            "F2",
            "$([System.String]::Copy('obj\\'))",
            "obj/",
            "obj\\",
            "obj\\",
        ),
        ("F3", "$(R.Replace('o','o'))", "obj/", "obj\\", "obj\\"),
        ("S1", "$(R)", "obj/", "obj\\", "obj\\"),
        // The whole-value pass: `xobj` exists, `obj` does not.
        ("S2", "x$(R)", "xobj/", "xobj\\", "xobj/"),
        ("S3", "q\\$(R)", "q\\obj/", "q\\obj\\", "q/obj/"),
        // The per-piece pass: the literal after the splice is its own piece.
        (
            "P1",
            "a\\x;$(Empty)b\\y",
            "a/x;b/y",
            "a\\x;b\\y",
            "a\\x;b/y",
        ),
        ("P2", "a\\x;b\\y", "a/x;b/y", "a\\x;b\\y", "a\\x;b\\y"),
        ("P3", "b\\y;a\\x", "b\\y;a\\x", "b\\y;a\\x", "b/y;a/x"),
        (
            "P4",
            "b\\y$(Empty);a\\x",
            "b\\y;a\\x",
            "b\\y;a\\x",
            "b/y;a/x",
        ),
    ];
    let props: Vec<(&str, &str)> = table.iter().map(|row| (row.0, row.1)).collect();
    let cwds: [&[&str]; 3] = [&["obj", "x", "nope", "c", "a"], &[], &["b", "xobj", "q"]];
    for (column, dirs) in cwds.iter().enumerate() {
        let cwd = tempfile::TempDir::new().unwrap();
        let cwd = borzoi_msbuild::observed::host_fs::canonicalize(cwd.path()).unwrap();
        let got = eval_properties_in(&cwd, dirs, &props);
        for (row, value) in table.iter().zip(&got) {
            let want = [row.2, row.3, row.4][column];
            assert_eq!(
                value, want,
                "{} = {} from a cwd holding {dirs:?}: MSBuild's fixup changed",
                row.0, row.1
            );
        }
    }
}

/// The resident oracle (`common::Oracle::spawn`) evaluates each project with
/// that project's own folder as its working directory, as a build started
/// there does, and asks afresh on every request: the same project answers
/// `obj/` while an `obj` directory sits beside it and `obj\` once it is gone,
/// so MSBuild keeps no cache of the directory check across evaluations. A
/// request naming its project by `project` (the `evaluated` op) moves too, a
/// folder that does not exist yet is created, and a request naming no project
/// (`expand`) runs where the child started, which holds no `obj`. The ops that
/// answer only whether design-time evaluation rejects a project move alike.
#[test]
#[cfg(not(windows))]
fn the_resident_oracle_evaluates_each_project_from_its_own_folder() {
    let root = tempfile::TempDir::new().unwrap();
    let root = borzoi_msbuild::observed::host_fs::canonicalize(root.path()).unwrap();
    let with = root.join("with");
    let without = root.join("without");
    std::fs::create_dir_all(with.join("obj")).unwrap();
    std::fs::create_dir_all(&without).unwrap();
    assert!(
        borzoi_msbuild::observed::host_fs::metadata(Path::new("obj")).is_err(),
        "the child's own start, this test's working directory, holds no `obj`"
    );
    let xml = "<Project><PropertyGroup><P>obj\\</P></PropertyGroup></Project>\n";
    let names = vec!["P".to_owned()];
    let mut oracle = common::Oracle::spawn();
    let ask = |oracle: &mut common::Oracle, dir: &Path| -> String {
        let values = oracle
            .project(xml, &names, Some(&dir.join("Fixup.proj")), &[])
            .expect("MSBuild evaluates the project");
        values["P"].clone()
    };
    assert_eq!(
        ask(&mut oracle, &with),
        "obj/",
        "an `obj` folder beside the project"
    );
    assert_eq!(
        oracle.expand("obj\\", &[]).as_deref(),
        Some("obj\\"),
        "a request naming no project, after one that moved"
    );
    assert_eq!(
        ask(&mut oracle, &without),
        "obj\\",
        "no `obj` folder beside the project"
    );
    let on_disk = with.join("OnDisk.proj");
    std::fs::write(&on_disk, xml).unwrap();
    let evaluated = oracle.evaluated(&on_disk, &[], &["P"], &[], &[]);
    assert_eq!(
        evaluated["properties"]["P"], "obj/",
        "a request naming its project by `project`"
    );
    assert_eq!(
        ask(&mut oracle, &root.join("not-yet")),
        "obj\\",
        "a folder that does not exist yet"
    );
    // MSBuild throws on `1 < abc`, which it reaches only where `$(P)` is
    // `obj/`.
    let rejected_beside_obj = "<Project><PropertyGroup><P>obj\\</P></PropertyGroup>\
         <PropertyGroup Condition=\"'$(P)' == 'obj/' And 1 &lt; abc\" /></Project>\n";
    for (dir, evaluates) in [(&with, false), (&without, true)] {
        let path = dir.join("Fixture.proj");
        let in_words = if evaluates { "evaluates" } else { "rejects" };
        assert_eq!(
            oracle
                .project_design_time(rejected_beside_obj, &names, Some(&path), &[])
                .is_some(),
            evaluates,
            "`project_design_time` {in_words} {path:?}"
        );
        assert_eq!(
            oracle.design_time_verdict(rejected_beside_obj, &path),
            Ok(evaluates),
            "`design_time_verdict` {in_words} {path:?}"
        );
        assert_eq!(
            oracle
                .design_time_rejection_code(rejected_beside_obj, &path)
                .map(|code| code.is_none()),
            Ok(evaluates),
            "`design_time_rejection_code` {in_words} {path:?}"
        );
    }
    std::fs::remove_dir(with.join("obj")).unwrap();
    assert_eq!(
        ask(&mut oracle, &with),
        "obj\\",
        "the same project once its `obj` folder is gone"
    );
}
