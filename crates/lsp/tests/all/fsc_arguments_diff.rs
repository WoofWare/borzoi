//! Compare how we read a compiler argument (`borzoi_msbuild::fsc_arguments`)
//! with how F#'s option parser does.
//!
//! The compiler service parses an argument list with `fsc`'s own options
//! (`GetParsingOptionsFromCommandLineArgs`), and says which symbols, language
//! version and source files came of it, and which errors. We try every
//! combination of a prefix, a name, a `+` or `-` after it, and an argument.
//!
//! The two must agree in both directions. What we read as an option that the
//! compiler has, it must take for that option, and what it does with an
//! argument, we must have read there. An option that's written wrongly, such as
//! `--define` with no symbol, does nothing, so there we only count.
//!
//! How the `Fsc` task splits `OtherFlags` into arguments comes before this.
//! `fsc_defines_grid` in the `borzoi-msbuild` crate checks that with real
//! builds.

use borzoi_msbuild::fsc_arguments::{FscArgument, FscOption, read};
use serde::Deserialize;

use crate::common::invoke_fcs_dump;

const PREFIXES: &[&str] = &["", "-", "--", "---", "/", "//", "-/", "/-", "#", " --"];

/// Names that set a symbol, a version, or neither; one in the wrong case; two
/// that no option has; and none.
const NAMES: &[&str] = &[
    "d",
    "define",
    "DEFINE",
    "langversion",
    "nooptimizationdata",
    "optimize",
    "O",
    "x",
    "nosuch",
    "",
];

const ENDS: &[&str] = &["", "+", "-"];

const ARGUMENTS: &[&str] = &[
    "", ":", ":8.0", ":a/b", ":a:b", ":/w/x.fs", "/b", "=X", " X", "::X",
];

/// The compiler's answer for one argument list.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Answer {
    defines: Vec<String>,
    lang_version: String,
    source_files: Vec<String>,
    errors: Vec<i32>,
}

/// What the compiler does with an option that's written as it should be.
#[derive(Debug, PartialEq, Eq)]
enum Effect {
    /// It defines this symbol.
    Defines(String),
    /// It takes this language version.
    Version(String),
    /// Nothing that we can see here, and it reports no error.
    Accepted,
}

/// What the compiler should do with `option`: `None` if it's one that the
/// compiler has, but not written as it should be, and an error if the compiler
/// has no such option.
fn effect(option: &FscOption) -> Result<Option<Effect>, ()> {
    let argument = option.argument.clone();
    let plain = ["d", "define", "langversion", "nooptimizationdata"];
    let name = option.name();
    if plain.contains(&name) && option.has_sign() {
        return Ok(None);
    }
    Ok(match name {
        "d" | "define" if !argument.is_empty() => Some(Effect::Defines(argument)),
        "langversion" if argument == "8.0" => Some(Effect::Version(argument)),
        "nooptimizationdata" | "optimize" | "O" if argument.is_empty() => Some(Effect::Accepted),
        "d" | "define" | "langversion" | "nooptimizationdata" | "optimize" | "O" => None,
        _ => return Err(()),
    })
}

/// The error for an option that the compiler doesn't have.
const UNRECOGNISED_OPTION: i32 = 243;

#[test]
fn an_argument_is_read_as_the_compiler_reads_it() {
    let mut arguments = vec![String::new()];
    for prefix in PREFIXES {
        for name in NAMES {
            for end in ENDS {
                for argument in ARGUMENTS {
                    arguments.push(format!("{prefix}{name}{end}{argument}"));
                }
            }
        }
    }
    let dir = tempfile::tempdir().expect("a temporary directory");
    let request = dir.path().join("arguments.json");
    // The first list is empty: what the compiler says with no arguments.
    let lists: Vec<Vec<&String>> = std::iter::once(vec![])
        .chain(arguments.iter().map(|argument| vec![argument]))
        .collect();
    std::fs::write(&request, serde_json::to_string(&lists).expect("JSON")).expect("write");
    let answers: Vec<Answer> =
        serde_json::from_str(&invoke_fcs_dump("fsc-options", &request)).expect("the answers");
    let (plain, answers) = answers.split_first().expect("an answer for the empty list");
    assert_eq!(answers.len(), arguments.len());

    let mut failures = Vec::new();
    let mut seen = Seen::default();
    for (argument, answer) in arguments.iter().zip(answers) {
        let ours = read(argument);
        let mut check = |ok: bool, what: &str| {
            if !ok {
                failures.push(format!("{argument:?}: {what}: {ours:?}, {answer:?}"));
            }
        };
        let unrecognised = answer.errors.contains(&UNRECOGNISED_OPTION);
        let defined: Vec<&String> = answer
            .defines
            .iter()
            .filter(|symbol| !plain.defines.contains(symbol))
            .collect();
        let version = (answer.lang_version != plain.lang_version).then_some(&answer.lang_version);

        // What we read, and what the compiler must then have done.
        let (mut files, mut symbols, mut versions) = (vec![], vec![], None);
        match &ours {
            FscArgument::NotAnOption(_) => {
                seen.not_an_option += 1;
                check(unrecognised, "the compiler reads an option");
            }
            FscArgument::File(file) => {
                seen.file += 1;
                files.push(file.clone());
            }
            FscArgument::ResponseFile(_) => unreachable!("no argument here starts with `@`"),
            FscArgument::Option(option) => match effect(option) {
                Err(()) => {
                    seen.unknown += 1;
                    check(unrecognised, "the compiler has such an option");
                }
                Ok(None) => seen.malformed += 1,
                Ok(Some(effect)) => {
                    check(answer.errors.is_empty(), "the compiler reports an error");
                    match effect {
                        Effect::Defines(symbol) => {
                            seen.defines += 1;
                            symbols.push(symbol);
                        }
                        Effect::Version(version) => {
                            seen.version += 1;
                            versions = Some(version);
                        }
                        Effect::Accepted => seen.accepted += 1,
                    }
                }
            },
        }
        // And it must have done nothing else.
        check(answer.source_files == files, "the source files");
        check(defined.iter().copied().eq(&symbols), "the symbols");
        check(version == versions.as_ref(), "the version");
    }
    assert!(
        failures.is_empty(),
        "{} of {} are read differently:\n{}",
        failures.len(),
        arguments.len(),
        failures[..failures.len().min(30)].join("\n")
    );
    // A change in how many are malformed is a change in what isn't compared.
    assert_eq!(
        seen,
        Seen {
            not_an_option: 614,
            file: 1366,
            unknown: 803,
            malformed: 170,
            defines: 18,
            version: 2,
            accepted: 28,
        },
        "how often each kind came up"
    );
}

/// How often each kind of argument came up.
#[derive(Debug, Default, PartialEq, Eq)]
struct Seen {
    not_an_option: usize,
    file: usize,
    /// An option that the compiler doesn't have.
    unknown: usize,
    /// An option that it has, written wrongly.
    malformed: usize,
    defines: usize,
    version: usize,
    accepted: usize,
}
