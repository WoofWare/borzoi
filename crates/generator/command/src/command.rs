//! What `borzoi-generate` is told on its command line, and what it says.

use std::ffi::OsString;
use std::fmt::{self, Write as _};
use std::path::PathBuf;

use crate::project::{Change, Difference, Outdated, Shown};

/// How the command is used.
pub const USAGE: &str = "\
Usage: borzoi-generate [--check] MANIFEST

Writes the files that a project's manifest says are generated, where they are not on disk as
they are to be. The manifest of Foo.fsproj is Foo.fsproj.borzoi.toml.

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
    /// The manifest.
    pub manifest: PathBuf,
}

/// Why arguments are not the command's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BadArguments {
    /// None is a manifest.
    NoManifest,
    /// This is one too: a run is of one project.
    AnotherManifest(PathBuf),
    /// This starts with `-`, and is no option.
    NoOption(OsString),
}

impl fmt::Display for BadArguments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BadArguments::NoManifest => write!(f, "no manifest is given"),
            BadArguments::AnotherManifest(path) => {
                write!(
                    f,
                    "one manifest is taken at a time, and {} is another",
                    Shown(path)
                )
            }
            BadArguments::NoOption(option) => {
                write!(f, "there is no option {}", option.to_string_lossy())
            }
        }
    }
}

impl std::error::Error for BadArguments {}

impl Arguments {
    /// What `arguments`, without the program's name, say. After `--`, none is an option.
    ///
    /// # Errors
    ///
    /// If one is no option, or not one is a manifest.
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

/// What the command did, in words. It failed if there is an error.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Done {
    /// What it wrote: a line for each file.
    pub said: String,
    /// What went wrong: each a line or more, that start with the manifest.
    pub errors: String,
}

/// Does what `run` says.
pub fn execute(run: &Run) -> Done {
    let mut done = Done::default();
    let mut error = |what: &dyn fmt::Display| {
        writeln!(done.errors, "{}: error: {what}", Shown(&run.manifest)).expect("a string");
    };
    let outdated = match Outdated::of(&run.manifest) {
        Ok(outdated) => outdated,
        Err(errors) => {
            errors.iter().for_each(|what| error(what));
            return done;
        }
    };
    outdated.unexpected().iter().for_each(|what| error(what));
    if run.check {
        for Difference { path, change } in outdated.differences() {
            match change {
                Change::Missing => error(&format_args!("{path} is not generated yet")),
                Change::Differs => error(&format_args!("{path} is out of date")),
            }
        }
        return done;
    }
    if !outdated.unexpected().is_empty() {
        return done;
    }
    let written = outdated.write();
    if let Some(what) = written.error {
        error(&what);
    }
    for file in written.files {
        writeln!(done.said, "wrote {file}").expect("a string");
    }
    done
}
