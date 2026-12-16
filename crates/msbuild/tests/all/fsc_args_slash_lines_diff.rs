//! The typed reading of fsc's arguments
//! ([`borzoi_oracle_harness::fsc_args::FscArguments`]) held to fsc itself on
//! the lines whose reading turns on fsc's option table: a `/`-led line that is
//! no switch (another `/` in it), `/X:/path`, which fsc takes as an option
//! only when one of its options named `X` accepts that argument, and as a
//! positional argument otherwise; and, as the other side of that rule, a
//! `/`-led switch (`/out:Other.dll`, no other `/`), which fsc takes as an
//! option whatever its name's length.
//!
//! For every letter and every installed SDK's `fsc.dll`, a response file holds
//! the one line, naming a file that does not exist. fsc's verdict on each is
//! read positively, from a compile that ran to its diagnostics (it exits 1):
//! a line it takes for a source draws "source file could not be found"
//! (FS0225) naming it; a line it takes for an option leaves no inputs
//! (FS0207). A report with neither, or a child that did not exit 1, is no
//! verdict and fails the test. The reading must give the line the same role,
//! exactly: the one source, or the one option with the line's own name and
//! argument.

use crate::common;

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use borzoi_msbuild::observed::host_fs;
use borzoi_oracle_harness::BoundedCommand;
use borzoi_oracle_harness::fsc_args::{FscArguments, FscOption};

/// Every `fsc.dll` of an SDK installed under the devshell's dotnet root.
fn compilers() -> Vec<std::path::PathBuf> {
    let sdks = common::dotnet_root_from_env().join("sdk");
    let mut found: Vec<_> = host_fs::read_dir(&sdks)
        .unwrap_or_else(|e| panic!("listing {}: {e}", sdks.display()))
        .map(|entry| entry.unwrap_or_else(|e| panic!("listing {}: {e}", sdks.display())))
        .map(|entry| entry.path().join("FSharp").join("fsc.dll"))
        .filter(|fsc| fsc.host_is_file())
        .collect();
    found.sort();
    assert!(!found.is_empty(), "no fsc.dll under {}", sdks.display());
    found
}

/// The role a line plays in a compile.
#[derive(Debug, PartialEq, Eq)]
enum Role {
    Source,
    Option,
}

/// fsc's verdict on the response file `rsp` whose last line is `line`: a
/// compile that ran to its diagnostics, or a panic naming what it printed.
fn fsc_role(fsc: &Path, rsp: &Path, line: &str) -> Role {
    let mut cmd = Command::new("dotnet");
    cmd.arg(fsc).arg(format!("@{}", rsp.display()));
    let out = BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(120))
        .run()
        .unwrap_or_else(|e| panic!("{}: {e}", fsc.display()));
    let report = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let no_verdict = |why: &str| -> ! {
        panic!(
            "{}: {line}: {why} ({}):\n{report}",
            fsc.display(),
            out.status
        )
    };
    if out.status.code() != Some(1) {
        no_verdict("fsc did not exit 1");
    }
    let source = report
        .lines()
        .any(|l| l.contains("FS0225") && l.contains(line));
    let no_inputs = report.lines().any(|l| l.contains("FS0207"));
    match (source, no_inputs) {
        (true, false) => Role::Source,
        (false, true) => Role::Option,
        (true, true) => no_verdict("fsc reported the line as a source and no inputs"),
        (false, false) => no_verdict("fsc reported neither the line as a source nor no inputs"),
    }
}

/// Our reading's role for `line`, the last of `rsp_text`, whose earlier lines
/// are `leading` options: the one source, or the one option `expected`.
fn our_role(rsp_text: &str, line: &str, leading: usize, expected: &FscOption) -> Role {
    let args = FscArguments::parse(rsp_text).unwrap_or_else(|e| panic!("{line}: {e:?}"));
    if args.options.len() == leading && args.sources == [line] {
        Role::Source
    } else if args.options.len() == leading + 1
        && args.options.last() == Some(expected)
        && args.sources.is_empty()
    {
        Role::Option
    } else {
        panic!("{line}: read as neither the one source nor the one option {expected:?}: {args:?}")
    }
}

use borzoi_msbuild::observed::host_fs::HostPath;

#[test]
fn slash_led_lines_read_as_fsc_reads_them() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    // Each case is `/name:argument`.
    let mut cases: Vec<(String, String)> = ('a'..='z')
        .chain('A'..='Z')
        .map(|letter| {
            (
                letter.to_string(),
                format!("/nonexistent/borzoi/F{letter}.fs"),
            )
        })
        .collect();
    // A switch: no other `/`, a name of more than one letter.
    cases.push(("out".to_string(), "Other.dll".to_string()));
    let mut failures = Vec::new();
    for fsc in compilers() {
        // How many lines fsc took for a source and for an option.
        let mut roles = [0usize; 2];
        for (name, argument) in &cases {
            let line = format!("/{name}:{argument}");
            let rsp_text = format!("--target:library\n-o:{}/Out.dll\n{line}\n", dir.display());
            let rsp = dir.join(format!("{name}.rsp"));
            std::fs::write(&rsp, &rsp_text).unwrap();
            let expected = FscOption {
                name: name.clone(),
                argument: argument.clone(),
            };
            let ours = our_role(&rsp_text, &line, 2, &expected);
            let theirs = fsc_role(&fsc, &rsp, &line);
            roles[usize::from(theirs == Role::Option)] += 1;
            if ours != theirs {
                failures.push(format!(
                    "{}: {line}: we read {ours:?}, fsc {theirs:?}",
                    fsc.display()
                ));
            }
        }
        // Each role is reached on every compiler.
        assert!(roles.iter().all(|&n| n > 0), "{}: {roles:?}", fsc.display());
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
