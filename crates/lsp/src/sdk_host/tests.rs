use super::*;

/// The helper's framing of `values` and `returned`, as `helper::main`
/// writes it.
fn frame(values: &[(i32, &[u8])], returned: i32) -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in values {
        out.push(VALUE_TAG);
        out.extend(key.to_le_bytes());
        out.extend(u32::try_from(value.len()).unwrap().to_le_bytes());
        out.extend(*value);
    }
    out.push(RETURNED_TAG);
    out.extend(returned.to_le_bytes());
    out
}

/// Every answer the framing carries reads back as written, whatever bytes
/// its values hold (line breaks, NULs aside, the framing's own tags,
/// non-UTF-8), and every proper prefix of it, and it with anything after,
/// is no answer.
#[test]
fn the_framing_reads_back_exactly_what_was_written() {
    let hostile: [&[u8]; 6] = [
        b"",
        b"/usr/share/dotnet/sdk/10.0.401",
        b"line\nbreak\r\n",
        b"VR\x00\x01\x02",
        b"\xff\xfe not utf-8",
        b"valid",
    ];
    for count in 0..=3 {
        for start in 0..hostile.len() {
            let values: Vec<(i32, &[u8])> = (0..count)
                .map(|i| (i as i32 - 1, hostile[(start + i) % hostile.len()]))
                .collect();
            for returned in [0, -1, 0x8000_809b_u32 as i32] {
                let bytes = frame(&values, returned);
                let answer = parse_answer(&bytes).unwrap();
                assert_eq!(
                    answer,
                    Answer {
                        values: values.iter().map(|(k, v)| (*k, v.to_vec())).collect(),
                        returned,
                    }
                );
                for cut in 0..bytes.len() {
                    assert!(parse_answer(&bytes[..cut]).is_err(), "{:?}", &bytes[..cut]);
                }
                let mut longer = bytes.clone();
                longer.push(b'R');
                assert!(parse_answer(&longer).is_err());
            }
        }
    }
    assert!(parse_answer(b"X").unwrap_err().contains("no kind"));
}

/// The listed SDK directories of a reading.
fn listed() -> BTreeSet<PathBuf> {
    BTreeSet::from([
        PathBuf::from("/usr/share/dotnet/sdk/10.0.112"),
        PathBuf::from("/usr/share/dotnet/sdk/10.0.401"),
    ])
}

/// An answer resolves only where hostfxr returned success, named one
/// resolved directory that is a listed one byte for byte, and named its
/// `global.json` valid or absent; each decline names its clause.
#[test]
fn an_answer_resolves_only_a_listed_directory_under_a_usable_global_json() {
    let resolved: &[u8] = b"/usr/share/dotnet/sdk/10.0.401";
    let answer = |values: &[(i32, &[u8])], returned: i32| Answer {
        values: values.iter().map(|(k, v)| (*k, v.to_vec())).collect(),
        returned,
    };
    for state in [&b"valid"[..], b"not_found"] {
        assert_eq!(
            resolution_of(
                &answer(
                    &[(RESOLVED_SDK_DIR, resolved), (GLOBAL_JSON_STATE, state)],
                    0
                ),
                &listed()
            ),
            Resolution::Resolves(PathBuf::from("/usr/share/dotnet/sdk/10.0.401"))
        );
    }
    let declines = |answer: Answer, why: &str| {
        let resolution = resolution_of(&answer, &listed());
        assert!(
            matches!(&resolution, Resolution::Declines(text) if text.contains(why)),
            "{answer:?}: {resolution:?}"
        );
    };
    for state in [
        &b"invalid_json"[..],
        b"invalid_data",
        b"__invalid_data_no_fallback",
        b"",
    ] {
        declines(
            answer(
                &[(RESOLVED_SDK_DIR, resolved), (GLOBAL_JSON_STATE, state)],
                0,
            ),
            "global.json it reads as",
        );
    }
    declines(answer(&[(RESOLVED_SDK_DIR, resolved)], 0), "state once");
    declines(
        answer(
            &[
                (RESOLVED_SDK_DIR, resolved),
                (GLOBAL_JSON_STATE, b"valid"),
                (GLOBAL_JSON_STATE, b"valid"),
            ],
            0,
        ),
        "state once",
    );
    declines(
        answer(&[(GLOBAL_JSON_STATE, b"valid")], 0x8000_809b_u32 as i32),
        "resolved no SDK",
    );
    declines(
        answer(
            &[(RESOLVED_SDK_DIR, resolved), (GLOBAL_JSON_STATE, b"valid")],
            1,
        ),
        "resolved no SDK",
    );
    declines(
        answer(&[(GLOBAL_JSON_STATE, b"valid")], 0),
        "one resolved SDK directory",
    );
    declines(
        answer(
            &[
                (RESOLVED_SDK_DIR, resolved),
                (RESOLVED_SDK_DIR, resolved),
                (GLOBAL_JSON_STATE, b"valid"),
            ],
            0,
        ),
        "one resolved SDK directory",
    );
    // A directory the reading never listed: another root, a trailing
    // separator, a relative spelling, an SDK added since.
    for other in [
        &b"/opt/dotnet/sdk/10.0.401"[..],
        b"/usr/share/dotnet/sdk/10.0.401/",
        b"sdk/10.0.401",
        b"/usr/share/dotnet/sdk/10.0.999",
    ] {
        declines(
            answer(
                &[(RESOLVED_SDK_DIR, other), (GLOBAL_JSON_STATE, b"valid")],
                0,
            ),
            "no SDK directory the install listed",
        );
    }
}

/// A canonical version is `major.minor.patch[-prerelease]` with no leading
/// zeros, no empty identifier, no build metadata and every number within
/// `i32`'s range; anything else is not one.
#[test]
fn only_a_canonical_version_reads_as_one() {
    for text in [
        "10.0.12",
        "0.0.0",
        "10.0.100-rc.1.26425.128",
        "1.2.3-alpha-1",
        "1.2.3-0",
        "2147483647.0.0",
        "1.0.0-2147483647",
    ] {
        assert!(canonical_version(text).is_some(), "{text}");
    }
    for text in [
        "",
        "10.0",
        "10.0.12.1",
        "010.0.12",
        "10.0.012",
        "10.0.12+build",
        "10.0.12-",
        "10.0.12-rc..1",
        "10.0.12-01",
        "10.0.12-rc_1",
        "v10.0.12",
        " 10.0.12",
        "10.0.12\n",
        "99999999999999999999.0.0",
        "2147483648.0.0",
        "4294967296.0.0",
        "1.4294967296.0",
        "1.0.0-4294967296",
    ] {
        assert!(canonical_version(text).is_none(), "{text:?}");
    }
}

/// Canonical versions order as semantic versioning orders them: by core,
/// a release above its prereleases, numeric identifiers by value and below
/// alphanumeric ones, a longer identifier list above its prefix.
#[test]
fn canonical_versions_order_by_precedence() {
    let ordered = [
        "1.0.0-0",
        "1.0.0-2",
        "1.0.0-10",
        "1.0.0-alpha",
        "1.0.0-alpha.1",
        "1.0.0-beta",
        "1.0.0",
        "1.0.1",
        "1.2.0",
        "10.0.0",
    ];
    for pair in ordered.windows(2) {
        assert!(
            canonical_version(pair[0]).unwrap() < canonical_version(pair[1]).unwrap(),
            "{} < {}",
            pair[0],
            pair[1]
        );
    }
}

/// A helper, launcher or project directory named by a relative path is
/// never asked about: `PATH` or the working directory would decide it.
#[test]
fn a_relative_path_is_not_asked_about() {
    let (helper, launcher, project) = (
        Path::new("/nonexistent/borzoi"),
        Path::new("/usr/bin/dotnet"),
        Path::new("/project"),
    );
    for (helper, launcher, project) in [
        (Path::new("borzoi"), launcher, project),
        (helper, Path::new("dotnet"), project),
        (helper, launcher, Path::new("project")),
    ] {
        let result = resolve_sdk(helper, launcher, project, &BTreeMap::new());
        assert!(
            matches!(&result, Err(why) if why.contains("relative")),
            "{result:?}"
        );
    }
}

/// A caller's environment that names a trace file, in either spelling,
/// declines before anything is read: the muxer creates that file before it
/// resolves, and it may be a `global.json` on the walk.
#[test]
fn an_environment_naming_a_trace_file_declines() {
    for setting in TRACE_FILE_SETTINGS {
        let environment =
            BTreeMap::from([(OsString::from(setting), OsString::from("global.json"))]);
        let resolution = resolve_sdk(
            Path::new("/nonexistent/borzoi"),
            Path::new("/nonexistent/dotnet"),
            Path::new("/nonexistent/project"),
            &environment,
        );
        assert!(
            matches!(&resolution, Ok(Resolution::Declines(why)) if why.contains(setting)),
            "{setting}: {resolution:?}"
        );
    }
}
