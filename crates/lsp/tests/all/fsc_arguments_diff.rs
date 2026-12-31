//! Compare how we read a compiler argument (`borzoi_msbuild::fsc_arguments`)
//! with how F#'s option parser does.
//!
//! The compiler service parses an argument list with `fsc`'s own options
//! (`GetParsingOptionsFromCommandLineArgs`), and says which symbols, language
//! version and source files came of it, and which errors. We try every
//! combination of a prefix, a name, a `+` or `-` after it, and an argument.
//!
//! How the `Fsc` task splits `OtherFlags` into arguments comes before this.
//! `fsc_defines_grid` in the `borzoi-msbuild` crate checks that with real
//! builds.

use borzoi_msbuild::fsc_arguments::{FscArgument, read};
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
    let mut seen = [0usize; 5];
    for (argument, answer) in arguments.iter().zip(answers) {
        let ours = read(argument);
        let mut check = |ok: bool, what: &str| {
            if !ok {
                failures.push(format!("{argument:?}: {what}: {ours:?}, {answer:?}"));
            }
        };
        let is_file = matches!(ours, FscArgument::File(_));
        check(
            is_file != answer.source_files.is_empty(),
            "whether it's a source file",
        );
        let unrecognised = answer.errors.contains(&UNRECOGNISED_OPTION);
        match &ours {
            FscArgument::NotAnOption(_) => {
                seen[0] += 1;
                check(unrecognised, "the compiler reads an option");
            }
            FscArgument::File(file) => {
                seen[1] += 1;
                check(answer.source_files == [file.clone()], "the file");
            }
            FscArgument::ResponseFile(_) => unreachable!("no argument here starts with `@`"),
            FscArgument::Option(option) => {
                seen[2] += 1;
                let known = [
                    "d",
                    "define",
                    "langversion",
                    "nooptimizationdata",
                    "optimize",
                    "O",
                ];
                if !known.contains(&option.name()) {
                    check(unrecognised, "the compiler has such an option");
                }
            }
        }
        // What the option does, wherever it does something.
        let does = |name: &str| match &ours {
            FscArgument::Option(option) if option.is(name) => Some(option.argument.clone()),
            _ => None,
        };
        let defined: Vec<&String> = answer
            .defines
            .iter()
            .filter(|symbol| !plain.defines.contains(symbol))
            .collect();
        if !defined.is_empty() {
            seen[3] += 1;
            let ours = does("d").or(does("define"));
            check(ours.as_ref() == defined.first().copied(), "the symbol");
        }
        if answer.lang_version != plain.lang_version {
            seen[4] += 1;
            check(does("langversion").as_deref() == Some("8.0"), "the version");
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} are read differently:\n{}",
        failures.len(),
        arguments.len(),
        failures[..failures.len().min(30)].join("\n")
    );
    assert!(
        seen.iter().all(|count| *count > 0),
        "every kind of argument is tried: {seen:?}"
    );
}
