//! Generate .NET SDK version strings to test against the .NET host.
//!
//! The MSBuild tests use them both as SDK versions in `global.json` and
//! as directory names under `sdk/`. Some strings contain a NUL, so check
//! that a string is a valid path component before creating a directory.

/// Returns a sorted list of distinct variants of a release version,
/// including the original. For example, `8.0.203` produces `08.0.203`,
/// `8.0.2xx` and `8.0.203-preview.1` among others.
///
/// The list includes both valid and malformed versions. It varies the
/// number of components, the digits and signs in each component, whitespace,
/// feature bands, and prerelease and build suffixes.
///
/// # Panics
///
/// Pass three dot-separated groups of ASCII digits. Each must fit in
/// a `u64`. Other inputs can cause a panic.
pub fn spellings(pin: &str) -> Vec<String> {
    let parts: Vec<&str> = pin.split('.').collect();
    let [major, minor, patch] = parts.as_slice() else {
        panic!("the pin {pin} is a release major.minor.patch");
    };
    let digits_from = |c: &str, zero: u32| -> String {
        c.chars()
            .map(|d| char::from_u32(zero + d.to_digit(10).unwrap()).unwrap())
            .collect()
    };
    // Adding a power of two preserves the low bits. A parser that
    // silently wraps an overflow can then accept the original version.
    let wrap = |c: &str, bits: u32| -> String {
        (u128::from(c.parse::<u64>().unwrap()) + (1u128 << bits)).to_string()
    };
    let component_spellings = |c: &str| -> Vec<String> {
        let mut first_digit = digits_from(&c[..1], 0xFF10);
        first_digit.push_str(&c[1..]);
        vec![
            format!("0{c}"),
            format!("00{c}"),
            format!("+{c}"),
            format!("-{c}"),
            format!(" {c}"),
            format!("{c} "),
            format!("{c}\t"),
            String::new(),
            digits_from(c, 0xFF10),
            digits_from(c, 0x0660),
            first_digit,
            format!("0x{:x}", c.parse::<u64>().unwrap()),
            wrap(c, 31),
            wrap(c, 32),
            wrap(c, 64),
            "9".repeat(30),
        ]
    };
    let components = [*major, *minor, *patch];
    let mut out = Vec::new();
    for at in 0..components.len() {
        for spelt in component_spellings(components[at]) {
            let mut rewritten = components.map(str::to_owned);
            rewritten[at] = spelt;
            out.push(rewritten.join("."));
        }
    }
    let band = patch.parse::<u64>().unwrap() / 100;
    out.extend([
        pin.to_owned(),
        format!(" {pin}"),
        format!("{pin} "),
        format!("\t{pin}"),
        format!("{pin}\n"),
        format!("{major}.{minor}"),
        major.to_string(),
        format!("{pin}.0"),
        format!("{pin}.1"),
        format!("{pin}.0.0"),
        format!(".{pin}"),
        format!("{pin}."),
        format!("v{pin}"),
        format!("V{pin}"),
        format!("{major}.{minor}.{band}xx"),
        format!("{major}.{minor}.{band}XX"),
        format!("{major}.{minor}.{band}0x"),
        format!("{major}.{minor}.0"),
        format!("{major}.{minor}.99"),
        format!("{major}.{minor}.100"),
        format!("{major}.{minor}.{band}00"),
        format!("{major}.{minor}.x"),
        format!("{major}.{minor}.*"),
    ]);
    for suffix in [
        "-preview.1",
        "-rc.1.24474.11",
        "-alpha",
        "-0",
        "-01",
        "\u{0}",
        "+build\u{0}bad",
        "-rc.1\u{0}",
        "-preview.01",
        "-RC.1",
        "-Preview.1",
        "-",
        "-.",
        "-a..b",
        "-a_b",
        "-é",
        "-rc.1+build",
        "+build",
        "+build.1",
        "+01",
        "+",
        "+b+c",
        "+build-x",
        "+é",
        " -preview",
        "--",
    ] {
        out.push(format!("{pin}{suffix}"));
    }
    // If the host wraps the numeric identifier to 1, this sorts before
    // `rc.10` even though the number we supplied is larger.
    for bits in [31u32, 32, 64] {
        out.push(format!("{pin}-rc.{}", (1u128 << bits) + 1));
    }
    out.sort();
    out.dedup();
    out
}
