//! Read a project's `OtherFlags` the way that the F# compiler does.
//!
//! Three programs handle the property's value on its way. The `Fsc` task splits
//! it into arguments at whitespace, and takes the quotes out. MSBuild writes
//! one argument to a line of a response file, and unless it runs on Windows, it
//! turns every `\` into a `/`. The compiler reads that file, and its option
//! parser reads each argument. [`other_flags`] follows them in turn, from these
//! places in the source of F# and MSBuild:
//!
//! - `AppendSwitchUnquotedIfNotNull` in `FSharpCommandLineBuilder.fs`;
//! - `AdjustCommandsForOperatingSystem` in `ToolTask.cs`;
//! - `ResponseFile.parseFile` in `CompilerOptions.fs`;
//! - `parseOption` in `ParseCompilerOptions`, in the same file.
//!
//! `fsc_arguments_diff` in the `borzoi` crate compares the last of these with
//! the compiler service, and `fsc_defines_grid` builds projects with such flags.

use crate::properties::path_fixup;

/// One argument, as the compiler's option parser first sees it. We don't check
/// that the compiler has such an option, or that its argument makes sense.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FscArgument {
    /// An option, such as `--optimize+`, `--define:X` or `/d:X`.
    Option(FscOption),
    /// `@file`: the compiler reads more arguments from that file.
    ResponseFile(String),
    /// Something with no option's prefix. The compiler takes it for a source
    /// file.
    File(String),
    /// It starts as an option does, but the compiler reads no name in it, and
    /// reports an error. An example is `-optimize`, which has one dash too few.
    NotAnOption(String),
}

/// An option's name and argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FscOption {
    /// What stands before the first `:`, without the prefix. It keeps the `+` or
    /// `-` at the end of a switch.
    token: String,
    /// What follows the first `:`, or nothing.
    pub argument: String,
}

impl FscOption {
    /// Whether this may be the option `name`. A `+` or `-` at the end says to
    /// turn a switch on or off, so it isn't part of the name.
    pub fn is(&self, name: &str) -> bool {
        self.token == name || self.name() == name
    }

    /// Whether the name has a `+` or `-` at its end.
    pub fn has_sign(&self) -> bool {
        self.name() != self.token
    }

    /// The option's name, without a `+` or `-` at its end.
    pub fn name(&self) -> &str {
        match self.token.strip_suffix(['+', '-']) {
            Some(name) if !name.is_empty() => name,
            _ => &self.token,
        }
    }
}

/// Every argument that the compiler may read from `flags`, the value of
/// `OtherFlags`.
///
/// Outside Windows, MSBuild may take the start of a value with a `\` in it for
/// a path, depending on what is on the disk, and then it turns every run of
/// slashes into one. That makes an option of the last argument in
/// `sub\A.fs //d:X`. In such a case this gives the arguments of both readings,
/// one after the other, with those that they share given twice. So ask if any
/// of them, or if all of them, are what you look for, and don't count them.
pub fn other_flags(flags: &str) -> Vec<FscArgument> {
    let mut arguments = arguments_of(flags);
    if let Some(as_path) = path_fixup::worlds(flags) {
        let as_path = arguments_of(&as_path);
        if as_path != arguments {
            arguments.extend(as_path);
        }
    }
    arguments
}

fn arguments_of(flags: &str) -> Vec<FscArgument> {
    let flags = if cfg!(windows) {
        flags.to_owned()
    } else {
        flags.replace('\\', "/")
    };
    split(&flags)
        .iter()
        // Quotes can hold a line break, and the response file has one argument
        // to a line. A `#` starts a comment there.
        .flat_map(|argument| argument.split(['\r', '\n']))
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| read(line.trim()))
        .collect()
}

/// Split `flags` at whitespace outside quotes, and take the quotes out, as the
/// `Fsc` task does. A quote can start and end anywhere in an argument.
fn split(flags: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    let mut argument: Option<String> = None;
    let mut quoted = false;
    for c in flags.chars() {
        if c.is_whitespace() && !quoted {
            arguments.extend(argument.take());
            continue;
        }
        let argument = argument.get_or_insert_default();
        if c == '"' {
            quoted = !quoted;
        } else {
            argument.push(c);
        }
    }
    arguments.extend(argument);
    arguments
}

/// Read one argument as the compiler's option parser does.
///
/// The prefix is `-` before a name of one character, and `--` before a longer
/// one. `/` does for both, but only if no other `/` follows, as the argument may
/// be a path. The exception is a name of one character that takes a value: so
/// `/r:a/b.dll` is a reference, and `/x:a/b.fs` a source file.
pub fn read(argument: &str) -> FscArgument {
    const ONE_CHARACTER_WITH_VALUE: [&str; 4] = ["I", "d", "o", "r"];
    if let Some(file) = argument.strip_prefix('@') {
        return FscArgument::ResponseFile(file.trim_start_matches('@').to_owned());
    }
    let slashed = argument
        .strip_prefix('/')
        .is_some_and(|rest| !rest.contains('/'));
    let mut chars = argument.chars();
    let (first, third) = (chars.next(), chars.nth(1));
    let length = argument.chars().count();
    let option = if !matches!(first, Some('-' | '/')) {
        ""
    } else if argument == "--" {
        argument
    } else if length == 2 || slashed || third == Some(':') {
        &argument[1..]
    } else {
        // A name of one character takes one dash.
        argument
            .strip_prefix("--")
            .filter(|rest| rest.chars().nth(1) != Some(':') && length > 3)
            .unwrap_or("")
    };
    let (token, value) = option.split_once(':').unwrap_or((option, ""));
    let is_path = first == Some('/') && !slashed && !ONE_CHARACTER_WITH_VALUE.contains(&token);
    if !token.is_empty() && !is_path {
        FscArgument::Option(FscOption {
            token: token.to_owned(),
            argument: value.to_owned(),
        })
    } else if argument.is_empty() || first == Some('-') || slashed {
        FscArgument::NotAnOption(argument.to_owned())
    } else {
        FscArgument::File(argument.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::{FscArgument, FscOption, other_flags, split};

    fn option(token: &str, argument: &str) -> FscArgument {
        FscArgument::Option(FscOption {
            token: token.into(),
            argument: argument.into(),
        })
    }

    /// Each of these is one of `fsc_defines_grid`'s builds, or follows from
    /// one.
    #[test]
    fn flags_are_split_as_the_task_and_the_response_file_split_them() {
        for (flags, expected) in [
            ("", vec![]),
            ("  \t\n ", vec![]),
            ("--a\t--b\n --c", vec!["--a", "--b", "--c"]),
            ("--doc:\"a b.xml\" x", vec!["--doc:a b.xml", "x"]),
            ("--de\"fi\"ne:X", vec!["--define:X"]),
            ("\"--a --b\"", vec!["--a --b"]),
            ("--a \"\" --b", vec!["--a", "", "--b"]),
            ("--open:\"a b", vec!["--open:a b"]),
            ("a\u{a0}b", vec!["a", "b"]),
        ] {
            assert_eq!(split(flags), expected, "{flags:?}");
        }
        assert_eq!(
            other_flags("\"--doc:a\n  /d:X \r\n\n#--define:Y\" \"\" #z"),
            [option("doc", "a"), option("d", "X")]
        );
    }

    /// What MSBuild does with a backslash, seen in the response files of real
    /// builds.
    #[cfg(not(windows))]
    #[test]
    fn a_backslash_becomes_a_slash() {
        for flags in ["\\d:X", "/d:X", "\\define:X"] {
            assert_eq!(
                other_flags(flags)
                    .iter()
                    .map(|argument| match argument {
                        FscArgument::Option(option) => option.argument.as_str(),
                        other => panic!("{flags}: {other:?}"),
                    })
                    .collect::<Vec<_>>(),
                ["X"],
                "{flags}"
            );
        }
        let file = |text: &str| FscArgument::File(text.into());
        assert_eq!(other_flags("--doc:a\\b.xml"), [option("doc", "a/b.xml")]);
        assert_eq!(other_flags("//d:X"), [file("//d:X")]);
        // If `sub` is a directory, the build defines X.
        assert_eq!(
            other_flags("sub\\A.fs //d:X"),
            [
                file("sub/A.fs"),
                file("//d:X"),
                file("sub/A.fs"),
                option("d", "X")
            ]
        );
    }

    /// `fsc_arguments_diff` in the `borzoi` crate tries every combination of
    /// prefix, name and argument against the compiler service.
    #[test]
    fn an_argument_is_read_by_its_prefix() {
        let not = |text: &str| FscArgument::NotAnOption(text.into());
        let file = |text: &str| FscArgument::File(text.into());
        for (argument, expected) in [
            ("--define:X", option("define", "X")),
            ("/define:X", option("define", "X")),
            ("-define:X", not("-define:X")),
            ("-d:X", option("d", "X")),
            ("/d:X", option("d", "X")),
            ("--d:X", not("--d:X")),
            ("-d", option("d", "")),
            ("--d", not("--d")),
            ("-O-", not("-O-")),
            ("/nooptimizationdata", option("nooptimizationdata", "")),
            ("--reference:a:b", option("reference", "a:b")),
            // With another slash in it, only a name of one character is read.
            ("/r:a/b.dll", option("r", "a/b.dll")),
            ("/reference:a/b.dll", file("/reference:a/b.dll")),
            ("/x:a/b.fs", file("/x:a/b.fs")),
            ("/O:a/b", file("/O:a/b")),
            ("//", file("//")),
            ("/home/me/X.fs", file("/home/me/X.fs")),
            ("X.fs", file("X.fs")),
            ("/", not("/")),
            ("-", not("-")),
            ("--", option("--", "")),
            ("@a.rsp", FscArgument::ResponseFile("a.rsp".into())),
        ] {
            assert_eq!(super::read(argument), expected, "{argument:?}");
        }
        for (argument, name) in [("--optimize+", "optimize"), ("/O-", "O"), ("/-", "-")] {
            let FscArgument::Option(read) = super::read(argument) else {
                panic!("{argument:?} is an option");
            };
            assert_eq!(read.name(), name);
            assert!(read.is(name));
        }
    }
}
