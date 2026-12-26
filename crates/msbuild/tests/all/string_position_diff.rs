//! Differential: `String.IndexOf`, `LastIndexOf`, `StartsWith`, `EndsWith` and
//! `Substring` against MSBuild's evaluator, certain-implies-exact.
//!
//! All but `Substring` compare by the build's culture, which the walk does not
//! know: Czech reads `ch` as one letter, so there `'chab'.IndexOf('c')` is -1
//! and `'chab'.StartsWith('c')` is false. The walk commits only where every
//! culture agrees: on a search for one ASCII punctuation character other than
//! `'`, found in ASCII text; and on a prefix or suffix of ASCII text unless it
//! matches and ends inside what may be one letter ([`one_letter`]). Thai's
//! searches ignore punctuation, and are out of domain
//! (`crates/msbuild/AGENTS.md`). So each commit is held to the MSBuild of every
//! SDK, and to MSBuild under the cultures of [`LOCALES`], which between them
//! read letters, a `'` and a minus sign otherwise than the invariant culture.
//!
//! `Substring` takes positions: a literal of digits, or one `$(…)` that is an
//! integer. A position out of range throws, and the walk declines.
//!
//! The Native AOT compiler's package names the OS it targets this way
//! ([`TARGET_OS`]), and chooses the file it imports by it.

use crate::common;

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use borzoi_msbuild::test_support::{PropertyMap, substitute};
use borzoi_msbuild::{ParsedProject, ProjectFile, PropertyRead};
use borzoi_oracle_harness::hostile::value::{self, Write};
use borzoi_oracle_harness::hostile::{Dimension, coverage};
use common::compile_order::xml_escaped;
use common::{Oracle, SplitMix64};

/// Cultures that read ASCII text otherwise than the invariant one: `ch` is one
/// letter in Czech, `dzs` in Hungarian and `'y` in Hausa, and Swedish writes a
/// negative number with U+2212.
const LOCALES: &[&str] = &["cs_CZ.UTF-8", "hu_HU.UTF-8", "ha_NG.UTF-8", "sv_SE.UTF-8"];

/// Property values searched and cut, and what each decodes to.
const TEXTS: &[(&str, &str)] = &[
    ("", ""),
    ("osx-arm64", "osx-arm64"),
    ("linux-musl-x64", "linux-musl-x64"),
    ("osx.11.0-arm64", "osx.11.0-arm64"),
    ("-", "-"),
    ("--a", "--a"),
    ("a--", "a--"),
    ("abc", "abc"),
    ("chab-dzsa.ch", "chab-dzsa.ch"),
    ("a'y-'y", "a'y-'y"),
    ("a%2db", "a-b"),
    ("a%252db", "a%2db"),
    ("a%20b%3b", "a b;"),
    ("a%0a-b", "a\n-b"),
    ("a%0d%0a-", "a\r\n-"),
    ("%00-a", "\0-a"),
    ("\u{e9}-a", "\u{e9}-a"),
    ("a-\u{ad}b", "a-\u{ad}b"),
    ("a\\b-c", "a\\b-c"),
];

/// What a sweep's random texts are drawn from: the letters the cultures of
/// [`LOCALES`] join, and punctuation.
const ALPHABET: &[u8] = b"chdzsyCHDZSY'-._/+;0";

/// [`TEXTS`], and a fixed-seed sample over [`ALPHABET`].
fn texts() -> Vec<(String, String)> {
    let mut rng = SplitMix64(0x05c4_1a57_1de8);
    let random = (0..60).map(|_| {
        let text: String = (0..1 + rng.below(9))
            .map(|_| char::from(ALPHABET[rng.below(ALPHABET.len())]))
            .collect();
        (text.clone(), text)
    });
    TEXTS
        .iter()
        .map(|(raw, decoded)| ((*raw).to_owned(), (*decoded).to_owned()))
        .chain(random)
        .collect()
}

/// Our expansion of `value` where we commit to one.
fn ours(value: &str, props: &[(String, String)]) -> Option<String> {
    let mut map = PropertyMap::new();
    for (name, value) in props {
        map.insert(name.clone(), value.clone());
    }
    let (expanded, issues) = substitute(value, &map);
    issues.is_empty().then_some(expanded)
}

/// The text a search or a cut is certain over: ASCII, with no `\`, which the
/// path fixup may respell.
fn plain(text: &str) -> bool {
    text.is_ascii() && !text.contains('\\')
}

/// Where `needle` is in `text`, in the domain of a search: over [`plain`] text
/// with no control character, for one punctuation character but `'`.
fn position(text: &str, needle: &str, last: bool) -> Option<usize> {
    let [needle] = needle.as_bytes() else {
        return None;
    };
    if !plain(text)
        || text.bytes().any(|b| b.is_ascii_control())
        || !needle.is_ascii_punctuation()
        || *needle == b'\''
    {
        return None;
    }
    let mut found = (0..text.len()).filter(|&at| text.as_bytes()[at] == *needle);
    if last {
        found.next_back()
    } else {
        found.next()
    }
}

/// Whether some culture may read `left` and `right`, side by side, as (part of)
/// one letter: both are letters, or one is and the other is a `'`.
fn one_letter(left: u8, right: u8) -> bool {
    let joins = |b: u8| b.is_ascii_alphabetic() || b == b'\'';
    joins(left) && joins(right) && (left, right) != (b'\'', b'\'')
}

/// Whether `text` starts (or, for `suffix`, ends) with `part`, in the domain of
/// that question: over [`plain`] text with no control character, unless `part`
/// matches and its inner end falls inside what may be [`one_letter`].
fn matches(text: &str, part: &str, suffix: bool) -> Option<bool> {
    let clean = |text: &str| plain(text) && !text.bytes().any(|b| b.is_ascii_control());
    if !clean(text) || !clean(part) {
        return None;
    }
    let (matched, end) = if suffix {
        (text.ends_with(part), text.len().wrapping_sub(part.len()))
    } else {
        (text.starts_with(part), part.len())
    };
    let bytes = text.as_bytes();
    let inside = matched && end > 0 && end < text.len() && one_letter(bytes[end - 1], bytes[end]);
    (!inside).then_some(matched)
}

/// `length` characters of `text` from `start`, or all from it.
fn cut(text: &str, start: usize, length: Option<usize>) -> Option<String> {
    if !plain(text) || start > text.len() {
        return None;
    }
    let rest = &text[start..];
    match length {
        None => Some(rest.to_owned()),
        Some(length) => (length <= rest.len()).then(|| rest[..length].to_owned()),
    }
}

/// MSBuild under every SDK of the devshell, and under each of [`LOCALES`].
fn oracles() -> Vec<(String, Oracle)> {
    let mut oracles = Oracle::spawn_for_each_sdk();
    for locale in LOCALES {
        oracles.push(((*locale).to_owned(), Oracle::spawn_with_locale(locale)));
    }
    oracles
}

/// The walk's evaluation of the project `xml`.
fn evaluate(xml: &str) -> ParsedProject {
    common::parse_fsproj_with_imports(
        &ProjectFile::buffer(Path::new("/repo/proj/Demo.fsproj"), xml).unwrap(),
        &HashMap::new(),
        &common::oracle_environment(),
        None,
        None,
    )
    .unwrap()
}

/// The value `read` claims MSBuild gives the property: a property it holds
/// unset reads as empty.
fn claimed(read: &PropertyRead) -> Option<&str> {
    match read {
        PropertyRead::Value(value) => Some(value),
        PropertyRead::Unset => Some(""),
        PropertyRead::UnsetInexact(_) | PropertyRead::Untrusted(_) => None,
    }
}

/// What a sweep has graded.
struct Grader {
    oracles: Vec<(String, Oracle)>,
    committed: usize,
    must_commit: usize,
    violations: Vec<String>,
}

impl Grader {
    fn new() -> Grader {
        Grader {
            oracles: oracles(),
            committed: 0,
            must_commit: 0,
            violations: Vec::new(),
        }
    }

    /// Grades `call` with `V` as `text`: what we commit to must be every
    /// MSBuild's value, and where `expected` holds one we must commit to it.
    fn grade(&mut self, call: &str, text: &str, expected: Option<String>) {
        let props = [("V".to_owned(), text.to_owned())];
        // Between sentinels, so no trimming of the body is taken for the
        // function's.
        let body = format!("|{call}|");
        let committed = ours(&body, &props);
        if let Some(expected) = expected {
            self.must_commit += 1;
            if committed.as_deref() != Some(format!("|{expected}|").as_str()) {
                self.violations.push(format!(
                    "{call} of {text:?}: must commit {expected:?}, we hold {committed:?}"
                ));
            }
        }
        let Some(committed) = committed else {
            return;
        };
        self.committed += 1;
        for (which, oracle) in &mut self.oracles {
            let theirs = oracle.expand_held(&body, &props);
            if theirs.as_deref() != Some(committed.as_str()) {
                self.violations.push(format!(
                    "{call} of {text:?}: we commit {committed:?}, MSBuild ({which}) gives {theirs:?}"
                ));
            }
        }
    }

    fn finish(self, what: &str) {
        println!(
            "{what}: {} committed, {} must commit",
            self.committed, self.must_commit
        );
        assert!(
            self.violations.is_empty(),
            "{} violations:\n{}",
            self.violations.len(),
            self.violations[..self.violations.len().min(40)].join("\n")
        );
        assert!(self.must_commit >= 300, "too few points in the domain");
    }
}

/// `needle` as a quoted argument, in a delimiter it does not hold.
fn quoted(needle: &str) -> String {
    let delimiter = if needle.contains('\'') { '`' } else { '\'' };
    format!("{delimiter}{needle}{delimiter}")
}

/// Every [`texts`] searched for every printable ASCII character, for none, for
/// two and for a character past ASCII, from both ends; and with the arguments
/// of the overloads the walk does not model.
#[test]
fn a_search_is_msbuilds_in_every_culture() {
    let mut grader = Grader::new();
    let mut needles: Vec<String> = (' '..='~').map(String::from).collect();
    needles.extend(["", "--", "-a", "ch", "\u{e9}", "%2d", "\u{ad}"].map(str::to_owned));
    for (raw, text) in texts() {
        for (member, last) in [("IndexOf", false), ("LastIndexOf", true)] {
            for needle in &needles {
                let argument = quoted(needle);
                // An escape in an argument is decoded, as `needle` then is.
                let decoded = if needle == "%2d" { "-" } else { needle };
                let expected = position(&text, decoded, last);
                grader.grade(
                    &format!("$(V.{member}({argument}))"),
                    &raw,
                    expected.map(|at| at.to_string()),
                );
            }
            let hyphen = position(&text, "-", last);
            for (call, expected) in [
                (format!("$(V.{}(-))", member.to_lowercase()), hyphen),
                (format!("$(V.{member}(`-`).ToString())"), hyphen),
                (format!("$(V.{member}())"), None),
                (format!("$(V.{member}(null))"), None),
                (format!("$(V.{member}('-', 1))"), None),
                (format!("$(V.{member}('-', 0, 1))"), None),
                (
                    format!("$(V.{member}('-', StringComparison.Ordinal))"),
                    None,
                ),
                (format!("$(V.{member}('$(V.Length)'))"), None),
                (format!("$(V.{member})"), None),
            ] {
                grader.grade(&call, &raw, expected.map(|at| at.to_string()));
            }
        }
    }
    grader.finish("IndexOf and LastIndexOf");
}

/// Every [`texts`] asked for each of its prefixes and suffixes, and for a table
/// of others.
#[test]
fn a_prefix_and_a_suffix_are_msbuilds_in_every_culture() {
    const OTHERS: &[&str] = &["win", "c", "h", "-", "'", "y", "arm64", "\u{e9}", "\u{ad}"];
    let mut grader = Grader::new();
    for (raw, text) in texts() {
        let ends = text.char_indices().map(|(at, _)| at).chain([text.len()]);
        let parts: BTreeSet<&str> = ends
            .flat_map(|at| [&text[..at], &text[at..]])
            .chain(OTHERS.iter().copied())
            .collect();
        for part in parts {
            // An argument is decoded, so a `%` is written as its escape.
            let argument = quoted(&part.replace('%', "%25"));
            if part.contains('\0') || part.contains(['\r', '\n']) {
                continue;
            }
            for (member, suffix) in [("StartsWith", false), ("EndsWith", true)] {
                let expected = matches(&text, part, suffix);
                grader.grade(
                    &format!("$(V.{member}({argument}))"),
                    &raw,
                    expected.map(|yes| if yes { "True" } else { "False" }.to_owned()),
                );
            }
        }
    }
    grader.finish("StartsWith and EndsWith");
}

/// Every [`texts`] cut at every pair of a table of positions.
#[test]
fn a_cut_is_msbuilds() {
    /// Spellings of a position, and what each is over a text, where the walk
    /// must read it.
    type Position = (&'static str, fn(&str) -> Option<usize>);
    const POSITIONS: &[Position] = &[
        ("0", |_| Some(0)),
        ("1", |_| Some(1)),
        (" 2 ", |_| Some(2)),
        ("03", |_| Some(3)),
        ("9", |_| Some(9)),
        ("2147483648", |_| None),
        ("99999999999999999999999", |_| None),
        ("$(V.Length)", |text| text.is_ascii().then_some(text.len())),
        ("$(V.IndexOf('-'))", |text| position(text, "-", false)),
        (" $(V.LastIndexOf('-'))", |text| position(text, "-", true)),
        // Spellings MSBuild reads and the walk need not, and ones it refuses.
        ("'1'", |_| None),
        ("+1", |_| None),
        ("-1", |_| None),
        ("1.0", |_| None),
        ("0x1", |_| None),
        ("", |_| None),
        ("null", |_| None),
        ("$(V)", |_| None),
        ("$(V.Length)1", |_| None),
        ("$(V.IndexOf('c'))", |_| None),
    ];
    let mut grader = Grader::new();
    for (raw, text) in texts() {
        for (start, at) in POSITIONS {
            let start_at = at(&text);
            grader.grade(
                &format!("$(V.Substring({start}))"),
                &raw,
                start_at.and_then(|at| cut(&text, at, None)),
            );
            for (length, of) in POSITIONS {
                let expected = start_at
                    .zip(of(&text))
                    .and_then(|(start, length)| cut(&text, start, Some(length)));
                grader.grade(&format!("$(V.SubString({start},{length}))"), &raw, expected);
            }
        }
        for call in [
            "$(V.Substring)",
            "$(V.Substring())",
            "$(V.Substring(0,1,1))",
        ] {
            grader.grade(call, &raw, None);
        }
        // A cut is a string: a member of one follows it, and an escape cut
        // from the text stays inert.
        grader.grade(
            "$(V.Substring(1).Length)",
            &raw,
            cut(&text, 1, None).map(|rest| rest.len().to_string()),
        );
        grader.grade("$(V.Substring(1))20b", &raw, None);
    }
    grader.finish("Substring");
}

/// Every hostile property value, and none, searched and cut, each in a whole
/// project that both sides evaluate: a value the walk holds must be every
/// MSBuild's. One that rejects the project gives none.
#[test]
fn a_hostile_text_is_searched_and_cut_as_msbuild_does() {
    const CALLS: &[&str] = &[
        "$(V.IndexOf('-'))",
        "$(V.LastIndexOf('-'))",
        "$(V.IndexOf('.'))",
        "$(V.IndexOf(';'))",
        "$(V.IndexOf('%'))",
        "$(V.Substring(0))",
        "$(V.Substring(1))",
        "$(V.Substring(0,1))",
        "$(V.Substring(1,$(V.Length)))",
        "$(V.Substring(0,$(V.LastIndexOf('-'))))",
        "$(V.StartsWith('osx'))",
        "$(V.EndsWith('arm64'))",
        "$(V.StartsWith('-'))",
    ];
    let mut oracles = oracles();
    let census = coverage::open(
        "crates/msbuild/tests/all/string_position_diff.rs",
        "string_position",
        &[],
    );
    let mut violations = Vec::new();
    let entries = value::alphabet().entries().iter().map(Some).chain([None]);
    for entry in entries {
        let hostile: BTreeSet<Dimension> = entry.iter().map(|entry| entry.dimension).collect();
        for plain in ["osx-arm64", "-", "a.b-c"] {
            let write = |text: &str| format!("<V>{}</V>", xml_escaped(text));
            let (before, after) = match entry {
                None => (write(plain), String::new()),
                Some(entry) => (
                    write(&entry.value.render(plain)),
                    match entry.value.write {
                        Write::Final => String::new(),
                        Write::ThenPlain => write(plain),
                    },
                ),
            };
            for call in CALLS {
                let xml = format!(
                    "<Project><PropertyGroup>{before}<R>{}</R>{after}</PropertyGroup></Project>",
                    xml_escaped(&format!("|{call}|"))
                );
                let ours = evaluate(&xml).property("R");
                let committed = claimed(&ours);
                census.reached(
                    &hostile,
                    if committed.is_some() {
                        "commit"
                    } else {
                        "decline"
                    },
                );
                let Some(committed) = committed else {
                    continue;
                };
                for (which, oracle) in &mut oracles {
                    let theirs = oracle
                        .project(&xml, &["R".to_owned()], None, &[])
                        .map(|values| values["R"].clone());
                    if theirs.is_some_and(|theirs| theirs != committed) {
                        violations.push(format!("{which}: we hold {committed:?} in {xml}"));
                    }
                }
            }
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         string_position_diff::",
    );
}

/// The cultures the sweeps run under answer a letter's search otherwise than
/// the invariant one, so an oracle that ran without them would show here; and
/// Thai's answers for punctuation are why a build under it is out of domain.
#[test]
fn the_cultures_differ_where_the_domain_ends() {
    let ask = |locale: &str, call: &str| {
        Oracle::spawn_with_locale(locale)
            .expand(call, &[])
            .unwrap_or_else(|| panic!("MSBuild rejects {call} under {locale}"))
    };
    // Beside other text: alone, a number is rendered in no culture.
    let call = |member: &str, text: &str, part: &str| {
        format!("|$([MSBuild]::ValueOrDefault(`{text}`, ``).{member}(`{part}`))")
    };
    let search = |text: &str, needle: &str| call("IndexOf", text, needle);
    assert_eq!(ask("en_US.UTF-8", &search("chab", "c")), "|0");
    assert_eq!(ask("cs_CZ.UTF-8", &search("chab", "c")), "|-1");
    assert_eq!(ask("hu_HU.UTF-8", &search("dzsa", "d")), "|-1");
    assert_eq!(ask("ha_NG.UTF-8", &search("'ya", "'")), "|-1");
    assert_eq!(ask("sv_SE.UTF-8", &search("a", "-")), "|\u{2212}1");
    assert_eq!(ask("en_US.UTF-8", &search("osx-arm64", "-")), "|3");
    assert_eq!(ask("th_TH.UTF-8", &search("osx-arm64", "-")), "|0");
    for (locale, member, text, part) in [
        ("cs_CZ.UTF-8", "StartsWith", "chab", "c"),
        ("cs_CZ.UTF-8", "EndsWith", "bach", "h"),
        ("hu_HU.UTF-8", "StartsWith", "winy", "win"),
        ("ha_NG.UTF-8", "StartsWith", "'ya", "'"),
    ] {
        assert_eq!(ask("en_US.UTF-8", &call(member, text, part)), "|True");
        assert_eq!(ask(locale, &call(member, text, part)), "|False");
    }
}

/// How `Microsoft.DotNet.ILCompiler.SingleEntry.targets` (9.0.13) names the OS
/// a Native AOT build targets, and then chooses between two files to import.
const TARGET_OS: &str = "\
    <_targetsNonPortableSdkRid>false</_targetsNonPortableSdkRid>
    <_targetsNonPortableSdkRid Condition=\"'$(RuntimeIdentifier)' == '$(NETCoreSdkRuntimeIdentifier)' and '$(RuntimeIdentifier)' != '$(NETCoreSdkPortableRuntimeIdentifier)'\">true</_targetsNonPortableSdkRid>
    <_originalTargetOS>$(RuntimeIdentifier.SubString(0, $(RuntimeIdentifier.LastIndexOf('-'))))</_originalTargetOS>
    <_originalTargetOS Condition=\"'$(_targetsNonPortableSdkRid)' == 'true'\">$(NETCoreSdkPortableRuntimeIdentifier.SubString(0, $(NETCoreSdkPortableRuntimeIdentifier.LastIndexOf('-'))))</_originalTargetOS>
    <_originalTargetOS Condition=\"$(_originalTargetOS.Contains('.'))\">$(_originalTargetOS.SubString(0, $(_originalTargetOS.IndexOf('.'))))</_originalTargetOS>
    <_originalTargetOS Condition=\"$(_originalTargetOS.StartsWith('win'))\">win</_originalTargetOS>
    <_targetOS>$(_originalTargetOS)</_targetOS>
    <_linuxToken>linux-</_linuxToken>
    <_linuxLibcFlavor Condition=\"$(_targetOS.StartsWith($(_linuxToken)))\">$(_targetOS.SubString($(_linuxToken.Length)))</_linuxLibcFlavor>
    <_targetOS Condition=\"$(_targetOS.StartsWith($(_linuxToken)))\">linux</_targetOS>
    <Imported Condition=\"'$(_targetOS)' == 'win'\">Windows</Imported>
    <Imported Condition=\"'$(_targetOS)' != 'win'\">Unix</Imported>";

/// [`TARGET_OS`] for each runtime identifier, on each SDK's own: the walk holds
/// MSBuild's value of every property wherever MSBuild evaluates the project. It
/// rejects one whose identifier has no `-`. `winy` starts with `win` in some
/// cultures and not in Hungarian, so there the walk holds no OS.
#[test]
fn a_native_aot_builds_target_os_is_msbuilds() {
    const NAMES: &[&str] = &[
        "_originalTargetOS",
        "_linuxLibcFlavor",
        "_targetOS",
        "Imported",
    ];
    let mut oracles = oracles();
    let mut imported = BTreeSet::new();
    let mut failures = Vec::new();
    let mut rejected = 0;
    for target in [
        "osx-arm64",
        "osx.11.0-arm64",
        "win-x64",
        "win10-x64",
        "linux-x64",
        "linux-musl-x64",
        "linux-bionic-arm64",
        "ubuntu.24.04-x64",
        "ios-arm64",
        "winy-x64",
        "any",
    ] {
        for (sdk, portable) in [
            ("osx-arm64", "osx-arm64"),
            ("ubuntu.24.04-x64", "linux-x64"),
        ] {
            let xml = format!(
                "<Project><PropertyGroup><RuntimeIdentifier>{target}</RuntimeIdentifier>\
                 <NETCoreSdkRuntimeIdentifier>{sdk}</NETCoreSdkRuntimeIdentifier>\
                 <NETCoreSdkPortableRuntimeIdentifier>{portable}\
                 </NETCoreSdkPortableRuntimeIdentifier>{TARGET_OS}</PropertyGroup></Project>"
            );
            let parsed = evaluate(&xml);
            let names: Vec<String> = NAMES.iter().map(|name| (*name).to_owned()).collect();
            for (which, oracle) in &mut oracles {
                let Some(theirs) = oracle.project(&xml, &names, None, &[]) else {
                    assert!(!target.contains('-'), "MSBuild ({which}) rejects {xml}");
                    rejected += 1;
                    continue;
                };
                for name in NAMES {
                    let read = parsed.property(name);
                    let ours = claimed(&read);
                    let undecided = target == "winy-x64" && ours.is_none();
                    if !undecided && ours != Some(theirs[*name].as_str()) {
                        failures.push(format!(
                            "{name} for {target} on {sdk}: we hold {read:?}, MSBuild ({which}) \
                             gives {:?}",
                            theirs[*name]
                        ));
                    }
                }
                imported.insert(theirs["Imported"].clone());
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(
        imported,
        BTreeSet::from(["Unix".to_owned(), "Windows".to_owned()])
    );
    assert!(rejected > 0, "MSBuild rejects an identifier with no `-`");
}
