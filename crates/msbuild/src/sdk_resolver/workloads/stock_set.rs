//! The workload set SDK 8's installers drop, and the hosts that meet it.
//!
//! An SDK 8 install holds a *baseline* workload set in the `8.0.100` band's
//! folder, whatever band the SDK is of, and every SDK in the dotnet root loads
//! it. Its last entry ends in a comma, which our reader of set files refuses, so
//! with SDK 8 anywhere in the root every host declined (#1134).
//!
//! How a provider treats that folder, its install state and its manifests
//! differs between bands and between builds of one band (#1015, #1792, #1793),
//! and what we model is SDK 10's. So the file is read for a closed list of hosts
//! ([`HostSdk`]), each held to its own resolver over perturbations of the real
//! root by `stock_root_diff`; every other host still declines on it.

use std::path::Path;

/// What the host SDK's provider makes of the stock baseline set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HostSdk {
    /// A release SDK 10.0.1xx to 10.0.4xx, whose rules are the ones we model: it
    /// passes the set over, as one of another band.
    Release10,
    /// SDK 8.0.407 to 8.0.428, which uses a set only where something opts in. We
    /// answer where nothing could: with no install state, no `global.json`
    /// setting and no set of its own band.
    Sdk8,
    /// Any other: it declines wherever the stock set is.
    Other,
}

impl HostSdk {
    /// By the version the SDK's directory is named.
    pub(super) fn of(sdk_version_dir: &Path) -> HostSdk {
        let version = sdk_version_dir.file_name().and_then(|name| name.to_str());
        let numbers: Option<Vec<u32>> = version.and_then(|version| {
            version
                .split('.')
                .map(|n| {
                    let plain =
                        n.bytes().all(|b| b.is_ascii_digit()) && (n == "0" || !n.starts_with('0'));
                    plain.then(|| n.parse().ok()).flatten()
                })
                .collect()
        });
        match numbers.as_deref() {
            Some([10, 0, 100..=499]) => HostSdk::Release10,
            Some([8, 0, 407..=428]) => HostSdk::Sdk8,
            _ => HostSdk::Other,
        }
    }
}

/// The file name of the stock set.
pub(super) const STOCK_SET_FILE: &str = "baseline.workloadset.json";

/// Whether `name` names a stock set's folder: `8.0.4NN-baseline.D.D`.
pub(super) fn is_stock_set_folder(name: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    name.strip_prefix("8.0.4")
        .and_then(|rest| rest.split_once("-baseline."))
        .is_some_and(|(patch, build)| {
            patch.len() == 2
                && digits(patch)
                && build
                    .split_once('.')
                    .is_some_and(|(date, revision)| digits(date) && digits(revision))
        })
}

/// The stock set's text without the comma after its last entry, where `text` is
/// written as the installers write it: `{`, a line `"ID": "VERSION/BAND",` for
/// each manifest, whose id is `Microsoft.NET.` and dotted words, and `}`.
pub(super) fn without_the_last_comma(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let ["{", entries @ .., "}"] = lines.as_slice() else {
        return None;
    };
    let word = |text: &str| {
        !text.is_empty()
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    };
    let stock = |line: &&str| {
        line.strip_prefix('"')
            .and_then(|line| line.strip_suffix("\","))
            .and_then(|line| line.split_once("\": \""))
            .and_then(|(id, value)| Some((id, value.split_once('/')?)))
            .is_some_and(|(id, (version, band))| {
                id.strip_prefix("Microsoft.NET.")
                    .is_some_and(|id| id.split('.').all(word))
                    && word(version)
                    && word(band)
            })
    };
    if entries.is_empty() || !entries.iter().all(stock) {
        return None;
    }
    let entries = entries.join("\n");
    Some(format!("{{\n{}\n}}", entries.strip_suffix(',')?))
}

/// `text`, a manifest, without the lines that are a comment and nothing else, as
/// SDK 8's Aspire manifest has one: `//` and printable ASCII, after a line that
/// ends where a value or a name is next (`{`, `[` or `,`). Any other comment is
/// left in, for the strict reader to refuse.
pub(super) fn without_comment_lines(text: &str) -> String {
    let blank = [' ', '\t', '\r'];
    let mut out: Vec<&str> = Vec::new();
    // Whether the last line kept that is not blank ends where a token is next.
    let mut a_token_is_next = false;
    for line in text.split('\n') {
        let content = line.trim_matches(blank);
        let comment =
            content.starts_with("//") && content.bytes().all(|b| b == b' ' || b.is_ascii_graphic());
        if comment && a_token_is_next {
            continue;
        }
        if !content.is_empty() {
            a_token_is_next = content.ends_with(['{', '[', ',']);
        }
        out.push(line);
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hosts_are_a_closed_list() {
        for (version, host) in [
            ("10.0.100", HostSdk::Release10),
            ("10.0.112", HostSdk::Release10),
            ("10.0.401", HostSdk::Release10),
            ("10.0.499", HostSdk::Release10),
            ("8.0.407", HostSdk::Sdk8),
            ("8.0.428", HostSdk::Sdk8),
            ("10.0.500", HostSdk::Other),
            ("10.0.99", HostSdk::Other),
            ("10.1.100", HostSdk::Other),
            ("10.0.100-rc.1.25451.107", HostSdk::Other),
            ("10.0.0401", HostSdk::Other),
            ("8.0.406", HostSdk::Other),
            ("8.0.429", HostSdk::Other),
            ("8.0.134", HostSdk::Other),
            ("8.0.318", HostSdk::Other),
            ("9.0.304", HostSdk::Other),
            ("11.0.100", HostSdk::Other),
            ("8.0", HostSdk::Other),
            ("", HostSdk::Other),
        ] {
            assert_eq!(
                HostSdk::of(&Path::new("/d/sdk").join(version)),
                host,
                "{version}"
            );
        }
    }

    #[test]
    fn only_a_stock_folder_is_one() {
        for name in ["8.0.425-baseline.26421.9", "8.0.413-baseline.1.0"] {
            assert!(is_stock_set_folder(name), "{name}");
        }
        for name in [
            "8.0.425",
            "8.0.425-baseline",
            "8.0.425-baseline.26421",
            "8.0.425-baseline.26421.9.1",
            "8.0.425-Baseline.26421.9",
            "8.0.4-baseline.1.1",
            "8.0.4255-baseline.1.1",
            "8.0.318-baseline.1.1",
            "8.0.425-baseline.a.9",
            "8.0.425-baseline..9",
        ] {
            assert!(!is_stock_set_folder(name), "{name}");
        }
    }

    #[test]
    fn only_a_stock_text_loses_its_comma() {
        let stock = "{\n\"Microsoft.NET.A.B\": \"1.0.0/8.0.100\",\n\"Microsoft.NET.C\": \"2.0.0-preview.1.2/8.0.100\",\n}\n";
        assert_eq!(
            without_the_last_comma(stock).as_deref(),
            Some(
                "{\n\"Microsoft.NET.A.B\": \"1.0.0/8.0.100\",\n\"Microsoft.NET.C\": \"2.0.0-preview.1.2/8.0.100\"\n}"
            )
        );
        for text in [
            "",
            "{\n}\n",
            "{\n\".\": \"1.0.0/8.0.100\",\n}\n",
            "{\n\"..\": \"1.0.0/8.0.100\",\n}\n",
            "{\n\"A\": \"1.0.0/8.0.100\",\n}\n",
            "{\n\"Microsoft.NET.\": \"1.0.0/8.0.100\",\n}\n",
            "{\n\"Microsoft.NET.A..B\": \"1.0.0/8.0.100\",\n}\n",
            "{\n\"Microsoft.NET.A\": \"1.0.0/8.0.100\"\n}\n",
            "{\n\"Microsoft.NET.A\": \"1.0.0\",\n}\n",
            "{\n\"Microsoft.NET.A\": \"1.0.0/8.0.100/x\",\n}\n",
            "{\n \"Microsoft.NET.A\": \"1.0.0/8.0.100\",\n}\n",
            "{\n\"Microsoft.NET.A\": \"1.0.0/8.0.100\",,\n}\n",
            "{\n// c\n\"Microsoft.NET.A\": \"1.0.0/8.0.100\",\n}\n",
            "{\n\"Microsoft.NET.A\": \"1.0.0/8.0.100\",\n}\nx",
            "{\"Microsoft.NET.A\": \"1.0.0/8.0.100\",}",
        ] {
            assert_eq!(without_the_last_comma(text), None, "{text:?}");
        }
    }

    #[test]
    fn only_whole_comment_lines_go() {
        assert_eq!(
            without_comment_lines(
                "{\n  \"a\": [\n    // x y\n    1\n  ],\n\n  // z\r\n  \"b\": 2\n}"
            ),
            "{\n  \"a\": [\n    1\n  ],\n\n  \"b\": 2\n}"
        );
        for text in [
            "{\n\"a\" // c\n: 1}",
            "{\"a\": 1\n// c\n}",
            "// c\n{}",
            "{\n// \u{e9}\n}",
            "{\n/* c */\n}",
            "{\n\"a\":\n// c\n1}",
        ] {
            assert_eq!(without_comment_lines(text), text, "{text:?}");
        }
    }
}
