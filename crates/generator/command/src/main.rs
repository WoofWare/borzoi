//! `borzoi-generate`: writes the files that projects generate, or checks that they are
//! written.

use std::io::Write as _;
use std::process::ExitCode;

use borzoi_generate::{Arguments, USAGE, execute};

fn main() -> ExitCode {
    let arguments = match Arguments::parse(std::env::args_os().skip(1)) {
        Ok(Arguments::Help) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Arguments::Run(run)) => run,
        Err(error) => {
            eprint!("borzoi-generate: {error}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let done = execute(&arguments);
    // A reader that has gone, as `| head` does, is no failure of ours.
    let _ = std::io::stdout().write_all(done.said.as_bytes());
    let _ = std::io::stderr().write_all(done.errors.as_bytes());
    if done.errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
