//! Check combinations of framework names, versions, platforms and
//! profiles against NuGet.
//!
//! A name is canonical when NuGet prints it back unchanged, ignoring
//! case. We check parsing for every canonical name in the generated set
//! whose platform name, if present, uses only ASCII letters.
//!
//! For each concrete framework the offline resolver accepts as a project
//! target, check every concrete candidate in that set. The resolver must
//! accept every library NuGet would allow and reject every library NuGet
//! would reject. Windows Phone, for instance, can occur as a library
//! target in this test even though we never resolve a Windows Phone
//! project.

use crate::common::Oracle;
use borzoi_nuget::NuGetFramework;

/// Generate short and long framework names, including portable libraries.
fn framework_names() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let fams: &[(&str, &[&str])] = &[
        (
            "net",
            &[
                "11", "20", "35", "40", "403", "45", "451", "452", "46", "461", "462", "47", "471",
                "472", "48", "481",
            ],
        ),
        ("net", &["5.0", "6.0", "7.0", "8.0", "9.0", "10.0"]),
        (
            "netstandard",
            &[
                "1.0", "1.1", "1.2", "1.3", "1.4", "1.5", "1.6", "2.0", "2.1",
            ],
        ),
        (
            "netcoreapp",
            &["1.0", "1.1", "2.0", "2.1", "2.2", "3.0", "3.1", "5.0"],
        ),
        ("netcore", &["", "45", "451", "50"]),
        // Identifier-name short aliases NuGet accepts (and some it doesn't —
        // netmicroframework/netplatform must stay Unsupported).
        ("netframework", &["45", "40", "472"]),
        ("silverlight", &["4", "5"]),
        ("windowsphone", &["", "8", "81"]),
        ("windows", &["", "8", "81"]),
        ("netmicroframework", &["", "1.0"]),
        ("netplatform", &["", "5.4"]),
        ("uap", &["", "10", "10.0", "10.0.14393", "10.0.16299"]),
        ("win", &["", "8", "81", "10"]),
        ("winrt", &["", "45"]),
        ("wp", &["", "7", "71", "8", "81"]),
        ("wpa", &["", "81"]),
        ("sl", &["3", "4", "5"]),
        ("monoandroid", &["", "10", "90", "12.0"]),
        ("monotouch", &["", "10"]),
        ("monomac", &["", "20"]),
        ("xamarinios", &["", "10"]),
        ("xamarinmac", &["", "20"]),
        ("xamarintvos", &[""]),
        ("xamarinwatchos", &[""]),
        ("tizen", &["", "40", "60"]),
        ("dnx", &["", "45", "451", "452"]),
        ("dnxcore", &["", "50"]),
        ("aspnet", &["", "50"]),
        ("aspnetcore", &["", "50"]),
        ("native", &[""]),
        ("netmf", &["", "1.0"]),
        ("netnano", &["1.0"]),
        (
            "dotnet",
            &["", "5.1", "5.2", "5.3", "5.4", "5.5", "5.6", "6.0"],
        ),
    ];
    for (fam, vers) in fams {
        for v in *vers {
            out.push(format!("{fam}{v}"));
        }
    }
    for base in ["net5.0", "net6.0", "net7.0", "net8.0"] {
        for plat in [
            "windows",
            "android",
            "ios",
            "macos",
            "maccatalyst",
            "tvos",
            "tizen",
            "browser",
        ] {
            out.push(format!("{base}-{plat}"));
            out.push(format!("{base}-{plat}10.0"));
            out.push(format!("{base}-{plat}10.0.19041"));
        }
    }
    for base in ["net40", "net45", "netstandard2.0", "netcoreapp3.1"] {
        // "wp"/"wp71" profiles canonicalise to WindowsPhone; "full" drops.
        for prof in ["client", "full", "cf", "wp", "wp71"] {
            out.push(format!("{base}-{prof}"));
        }
    }
    // Dead-framework version spreads (proven to only ever under-resolve, and
    // only as *projects* — never a live project — so they exercise the
    // envelope's dead side and confirm no live project over-resolves them as
    // candidates). Includes a verbatim (non-matching) portable member list.
    for f in [
        "wp",
        "wpa",
        "sl",
        "silverlight",
        "winrt",
        "dotnet",
        "windowsphone",
    ] {
        for v in ["", "5", "8", "81", "5.4", "10"] {
            out.push(format!("{f}{v}"));
        }
    }
    out.push("portable85-wp8+win81".to_owned());
    // Try every portable class library profile. Some profiles with
    // similar names differ in whether a .NET Android project can use them.
    let profiles = [
        2u32, 3, 4, 5, 6, 7, 14, 18, 19, 23, 24, 31, 32, 36, 37, 41, 42, 44, 46, 47, 49, 78, 84,
        88, 92, 95, 96, 102, 104, 111, 136, 143, 147, 151, 154, 157, 158, 225, 240, 255, 259, 328,
        336, 344, 459,
    ];
    for p in profiles {
        out.push(format!("portable-profile{p}"));
        out.push(format!("portable-Profile{p}"));
        // Include dotted portable versions (a component > 9 renders
        // dotted: "portable4.10-…", "portable10.0-…").
        for ver in ["", "45", "73", "4.10", "10.0"] {
            out.push(format!("portable{ver}-profile{p}"));
        }
    }
    for members in [
        "net45+win8",
        "net45+win8+wp8",
        "net45+win8+wp8+wpa81",
        "net40+sl5+win8+wp8",
        "net45+sl5+win8",
        "win8+net45",
        "net451+win81",
    ] {
        out.push(format!("portable-{members}"));
        for ver in ["45", "46", "85"] {
            out.push(format!("portable{ver}-{members}"));
        }
    }
    // Every identifier spelling NuGet canonicalises to `.NETPortable` is
    // a portable prefix: `netportable`, `NETPortable` and `.NETPortable`
    // alongside `portable`, each case-insensitively.
    for prefix in ["netportable", "NETPortable", ".NETPortable", ".netportable"] {
        for ver in ["", "45", "4.10"] {
            out.push(format!("{prefix}{ver}-profile7"));
            out.push(format!("{prefix}{ver}-net45+win8"));
            out.push(format!("{prefix}{ver}-net40+sl5+win8+wp8"));
            // A member carrying a profile throws under every spelling.
            out.push(format!("{prefix}{ver}-net45-client"));
            out.push(format!("{prefix}{ver}"));
        }
    }
    for (id, vs) in [
        ("NETFramework", &["v4.5", "v4"][..]),
        ("NETPortable", &["v4.5"][..]),
        ("NETMicroFramework", &["v1.0"][..]),
        ("NETPlatform", &["v5.4"][..]),
    ] {
        for v in vs {
            out.push(format!("{id},Version={v}"));
        }
    }
    for (id, vs) in [
        (".NETFramework", &["v4", "v4.5", "v4.7.2"][..]),
        (".NETCoreApp", &["v8", "v8.0", "v3.1"][..]),
        (".NETStandard", &["v2.0", "v2.1"][..]),
        (".NETPortable", &["v0.0", "v4.5", "v7.3", "v8.5"][..]),
        (".NETPlatform", &["v5.4"][..]),
        ("UAP", &["v10.0"][..]),
        ("Silverlight", &["v5.0"][..]),
        ("WindowsPhone", &["v8.0"][..]),
    ] {
        for v in vs {
            out.push(format!("{id},Version={v}"));
            out.push(format!("{id},Version={v},Profile=Profile259"));
            out.push(format!("{id},Version={v},Profile=Client"));
            out.push(format!("{id},Version={v},Profile=Full"));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Which project targets must we check? Keep this list independent of
/// the resolver so a change there cannot silently narrow this test.
fn is_resolver_target(f: &NuGetFramework) -> bool {
    matches!(
        f.framework(),
        ".NETFramework" | ".NETCoreApp" | ".NETStandard"
    )
}

fn oracle_text(resp: &serde_json::Value, field: &str) -> String {
    resp[field].as_str().unwrap_or("").to_owned()
}

#[test]
fn parse_and_compat_are_within_envelope() {
    let tfms = framework_names();
    let mut oracle = Oracle::spawn();
    let mut parse_fail: Vec<String> = Vec::new();
    // Frameworks both sides accept as canonical specifics — the compat pool.
    let mut canonical: Vec<(String, NuGetFramework)> = Vec::new();

    for op in ["parseFramework", "parseFolder"] {
        for t in &tfms {
            let ours = if op == "parseFramework" {
                NuGetFramework::parse(t)
            } else {
                NuGetFramework::parse_folder(t)
            };
            let resp = oracle.request(&serde_json::json!({"op": op, "input": t}));
            let ok = resp["ok"].as_bool().expect("ok");
            let oshort = oracle_text(&resp, "shortFolderName");
            let plat = oracle_text(&resp, "platform");
            // Canonical envelope: input equals its own short name, and the
            // platform (if any) is within our letters-only grammar.
            let canonical_input = oshort.eq_ignore_ascii_case(t)
                && (plat.is_empty() || plat.bytes().all(|b| b.is_ascii_alphabetic()));

            match (&ours, ok) {
                (Ok(f), true) if canonical_input => {
                    if f.short_folder_name().unwrap_or_default() != oshort
                        || f.framework() != oracle_text(&resp, "framework")
                        || f.version_string() != oracle_text(&resp, "version")
                        || f.profile().unwrap_or("") != oracle_text(&resp, "profile")
                    {
                        parse_fail.push(format!(
                            "[{op}] {t:?}: ours(short={:?} fw={} v={} prof={:?}) oracle(short={:?} fw={} v={} prof={:?})",
                            f.short_folder_name(), f.framework(), f.version_string(), f.profile().unwrap_or(""),
                            oshort, oracle_text(&resp, "framework"), oracle_text(&resp, "version"), oracle_text(&resp, "profile"),
                        ));
                    }
                    if op == "parseFramework" && f.is_specific_framework() {
                        canonical.push((t.clone(), f.clone()));
                    }
                }
                (Err(_), true) if canonical_input => {
                    parse_fail.push(format!("[{op}] {t:?}: we reject, oracle short={oshort:?}"));
                }
                (Ok(f), false) if f.is_specific_framework() => {
                    parse_fail.push(format!(
                        "[{op}] {t:?}: we invent specific {}, oracle rejects",
                        f.framework()
                    ));
                }
                _ => {}
            }
        }
    }

    assert!(
        parse_fail.is_empty(),
        "{} parse divergence(s) from NuGet.Frameworks; first {}:\n{}",
        parse_fail.len(),
        parse_fail.len().min(30),
        parse_fail
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        canonical.len() > 200,
        "canonical set too small: {}",
        canonical.len()
    );

    // Restrict the project side only. Packages can contain builds for
    // any framework, including ones we never target as a project.
    let mut divergences: Vec<String> = Vec::new();
    for (ps, pf) in &canonical {
        if !is_resolver_target(pf) {
            continue;
        }
        for (cs, cf) in &canonical {
            let resp = oracle.request(&serde_json::json!({
                "op": "isCompatible", "project": ps, "candidate": cs,
            }));
            if !resp["ok"].as_bool().expect("ok") {
                continue;
            }
            let theirs = resp["compatible"].as_bool().expect("compatible");
            let mine = NuGetFramework::is_compatible(pf, cf);
            if mine != theirs {
                let dir = if mine { "OVER" } else { "UNDER" };
                divergences.push(format!("{dir} {ps:?} <- {cs:?} (oracle={theirs})"));
            }
        }
    }

    assert!(
        divergences.is_empty(),
        "{} compat divergence(s) on a LIVE project (must be exact — \
         over-resolving selects an incompatible asset, under-resolving \
         skips a valid one); first {}:\n{}",
        divergences.len(),
        divergences.len().min(30),
        divergences
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
