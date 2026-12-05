//! Every way a .NET version can be misspelt, for a differential that hands
//! the .NET host a version it reads: a `global.json` pin
//! (`borzoi-msbuild`'s `global_json_host_field_diff`), or the name of an SDK
//! directory (its `sdk_directory_probe_diff`).

/// The spellings of `pin` (a release `major.minor.patch`), itself among them:
/// each of its three components rewritten each way a number can be
/// misspelt, and the whole version given another shape.
///
/// A component gains leading zeros or a sign, whitespace on either side, is
/// emptied, is spelt in non-ASCII digits (fullwidth, Arabic-Indic, or its
/// first digit only), as hexadecimal, or as a value past 2³¹, or one that
/// overflows a 32-bit or a 64-bit integer to its own value modulo the width,
/// or overflows outright. The whole version is surrounded by whitespace,
/// given two, one, four or five parts, an empty part at either end, a `v`
/// prefix, a prerelease or build suffix (well-formed or not, a NUL among
/// them, a numeric identifier past 2³¹, 2³² or 2⁶⁴ among them), a patch at a
/// feature band's edge (0, 99, 100, the pin's band's first), or a
/// feature-band spelling.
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
    // A numeric prerelease identifier past each integer width, by one: one
    // that wraps to 1 sorts below `rc.10` where the host wraps it.
    for bits in [31u32, 32, 64] {
        out.push(format!("{pin}-rc.{}", (1u128 << bits) + 1));
    }
    out.sort();
    out.dedup();
    out
}
