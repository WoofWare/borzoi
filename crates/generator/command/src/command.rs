//! What `borzoi-generate` is told on its command line, and what it says.

use std::ffi::OsString;
use std::fmt::{self, Write as _};
use std::path::PathBuf;

use crate::project::{Change, Outdated};

/// How the command is used.
pub const USAGE: &str = "\
Usage: borzoi-generate [--check] MANIFEST...

Writes the files that each project's manifest says are generated, where they are not on disk
as they are to be. The manifest of Foo.fsproj is Foo.fsproj.borzoi.toml.

  --check   Write nothing, and fail if a file is missing, differs or should not be there
  --help    Say this
";

/// What the command is told to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arguments {
    /// Say how it is used.
    Help,
    /// Generate.
    Run(Run),
}

/// What is generated, and whether it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// Whether nothing is written, and what would be is an error.
    pub check: bool,
    /// The manifests. There is one at least.
    pub manifests: Vec<PathBuf>,
}

/// Why arguments are not the command's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BadArguments {
    /// None is a manifest.
    NoManifest,
    /// This starts with `-`, and is no option.
    NoOption(OsString),
}

impl fmt::Display for BadArguments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BadArguments::NoManifest => write!(f, "no manifest is given"),
            BadArguments::NoOption(option) => {
                write!(f, "there is no option {}", option.to_string_lossy())
            }
        }
    }
}

impl std::error::Error for BadArguments {}

impl Arguments {
    /// What `arguments`, without the program's name, say. After `--`, every one is a manifest.
    ///
    /// # Errors
    ///
    /// If one is no option, or none is a manifest.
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
        if manifests.is_empty() {
            return Err(BadArguments::NoManifest);
        }
        Ok(Arguments::Run(Run { check, manifests }))
    }
}

/// What the command did, in words. It failed if there is an error.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Done {
    /// What it wrote: a line for each file.
    pub said: String,
    /// What went wrong: each a line or more, that start with the manifest it is about.
    pub errors: String,
}

/// Does what `run` says, of each manifest in turn, whatever becomes of the others.
pub fn execute(run: &Run) -> Done {
    let mut done = Done::default();
    for manifest in &run.manifests {
        let mut error = |what: &dyn fmt::Display| {
            writeln!(done.errors, "{}: error: {what}", manifest.display()).expect("a string");
        };
        let outdated = match Outdated::of(manifest) {
            Ok(outdated) => outdated,
            Err(errors) => {
                errors.iter().for_each(|what| error(what));
                continue;
            }
        };
        if run.check {
            for difference in outdated.differences() {
                let path = difference.path;
                error(&match difference.change {
                    Change::Missing => format!("{path} is not generated yet"),
                    Change::Differs => format!("{path} is out of date"),
                });
            }
        } else if let Err(what) = outdated.write() {
            error(&what);
        } else {
            for difference in outdated.differences() {
                writeln!(done.said, "wrote {}", difference.path).expect("a string");
            }
        }
    }
    done
}
