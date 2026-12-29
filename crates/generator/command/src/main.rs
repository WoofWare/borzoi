//! `doggerel` updates a project's generated files. With `--check`, it reports
//! differences and leaves the files untouched.
//!
//! The command exits with 0 on success, 2 for invalid arguments and 1 for
//! errors while generating, checking or writing files.

use std::io::Write as _;
use std::process::ExitCode;

use borzoi_generate::{Arguments, USAGE, execute};

fn main() -> ExitCode {
    let (stdout, stderr, exit_code) = match Arguments::parse(std::env::args_os().skip(1)) {
        Ok(Arguments::Help) => (USAGE.to_owned(), String::new(), ExitCode::SUCCESS),
        Ok(Arguments::Run(run)) => {
            let done = execute(&run);
            let code = if done.errors.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
            (done.said, done.errors, code)
        }
        Err(error) => {
            let errors = format!("doggerel: {error}\n\n{USAGE}");
            (String::new(), errors, ExitCode::from(2))
        }
    };
    // A command such as `head` can close the pipe after reading a few
    // lines. Keep Doggerel's exit code even if writing the rest fails.
    let _ = std::io::stdout().write_all(stdout.as_bytes());
    let _ = std::io::stderr().write_all(stderr.as_bytes());
    exit_code
}
