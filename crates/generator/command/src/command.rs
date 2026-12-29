//! Parse Doggerel's command line and run it for one project.

use std::ffi::OsString;
use std::fmt::{self, Write as _};
use std::path::PathBuf;

use crate::disk::Disk;
use crate::path::Shown;
use crate::project::{Error, Plan};

/// Help text for `doggerel --help` and command-line errors.
pub const USAGE: &str = "\
Usage: doggerel [--check] MANIFEST

Generate the files listed in MANIFEST. Doggerel writes only files that
are missing or out of date. For Foo.fsproj, use Foo.fsproj.doggerel.toml.

      --check   Report missing, outdated or unexpected files and exit
                with an error if any are found. Leave all files untouched.
  -h, --help    Show this help and exit.
";

/// The action requested on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arguments {
    /// Print [`USAGE`] and exit.
    Help,
    /// Generate or check a project's files.
    Run(Run),
}

/// The settings for one Doggerel run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// If true, report each missing or outdated output as an error and write nothing.
    pub check: bool,
    /// Path to the project's Doggerel manifest.
    pub manifest: PathBuf,
}

/// An error in the command-line arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BadArguments {
    /// The command line has no manifest path.
    NoManifest,
    /// The user supplied more than one manifest. The path is the second one.
    AnotherManifest(PathBuf),
    /// Doggerel didn't recognise this option.
    NoOption(OsString),
}

impl fmt::Display for BadArguments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BadArguments::NoManifest => write!(f, "expected a manifest path"),
            BadArguments::AnotherManifest(path) => {
                write!(f, "expected one manifest but also got {}", Shown(path))
            }
            BadArguments::NoOption(option) => {
                write!(f, "unknown option {}", Shown(option.as_ref()))
            }
        }
    }
}

impl std::error::Error for BadArguments {}

impl Arguments {
    /// Parses the arguments after the program name. Use `--` before a manifest
    /// path that starts with a dash, as in `doggerel -- -example.toml`.
    ///
    /// Parsing stops at `-h` or `--help` and returns [`Arguments::Help`] without
    /// checking how many manifest paths were supplied.
    ///
    /// # Errors
    ///
    /// Returns an error for an unknown option, a missing manifest path or
    /// more than one manifest path.
    pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Arguments, BadArguments> {
        let mut check = false;
        let mut manifests = Vec::new();
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            if argument == "--" {
                manifests.extend(arguments.by_ref().map(PathBuf::from));
            } else if argument == "--check" {
                check = true;
            } else if argument == "--help" || argument == "-h" {
                return Ok(Arguments::Help);
            } else if argument.as_encoded_bytes().starts_with(b"-") {
                return Err(BadArguments::NoOption(argument));
            } else {
                manifests.push(PathBuf::from(argument));
            }
        }
        let mut manifests = manifests.into_iter();
        let manifest = manifests.next().ok_or(BadArguments::NoManifest)?;
        match manifests.next() {
            Some(another) => Err(BadArguments::AnotherManifest(another)),
            None => Ok(Arguments::Run(Run { check, manifest })),
        }
    }
}

/// The text to print after a run. The run succeeded if [`Done::errors`] is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Done {
    /// Standard output, with one line for each file written before the run ended.
    pub said: String,
    /// Standard error. Each diagnostic starts with the manifest path and may
    /// span several lines.
    pub errors: String,
}

/// Generates the project's files and compares them with the files on disk.
///
/// In check mode, Doggerel reports differences without writing anything.
/// Otherwise it updates missing or outdated files. If a write fails, earlier
/// writes still take effect and [`Done::said`] lists them.
pub fn execute(run: &Run) -> Done {
    execute_among_others(run, &|| {})
}

/// Like [`execute`], but calls `others` before each filesystem operation.
///
/// A test can count calls to `others` and start a second Doggerel run on a
/// particular call. For example, the second run can create a directory just
/// as the first run is about to create it.
pub fn execute_among_others(run: &Run, others: &dyn Fn()) -> Done {
    let disk = Disk::new(others);
    let mut done = Done::default();
    let mut errors = Vec::new();
    match Plan::of(&disk, &run.manifest) {
        Err(wrong) => errors = wrong,
        Ok(plan) if run.check => {
            let changes = plan.changes.iter().map(|change| change.error());
            let changes: Vec<Error> = changes.collect();
            errors.extend(plan.in_the_way);
            errors.extend(changes);
        }
        Ok(plan) if !plan.in_the_way.is_empty() => errors = plan.in_the_way,
        Ok(plan) => {
            let (written, error) = plan.write(&disk);
            for file in written {
                writeln!(done.said, "wrote {file}").expect("a string");
            }
            errors.extend(error);
        }
    }
    for error in errors {
        let manifest = Shown(&run.manifest);
        writeln!(done.errors, "{manifest}: error: {error}").expect("a string");
    }
    done
}
