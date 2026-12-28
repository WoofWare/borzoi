//! `borzoi-generate`: writes the files that projects generate, or checks that they are
//! written.

use std::io::Write as _;
use std::process::ExitCode;

use borzoi_generate::{Arguments, USAGE, execute};

fn main() -> ExitCode {
    let (said, errors, code) = match Arguments::parse(std::env::args_os().skip(1)) {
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
            let errors = format!("borzoi-generate: {error}\n\n{USAGE}");
            (String::new(), errors, ExitCode::from(2))
        }
    };
    // A reader that has gone, as `| head` does, is no failure of ours.
    let _ = std::io::stdout().write_all(said.as_bytes());
    let _ = std::io::stderr().write_all(errors.as_bytes());
    code
}
