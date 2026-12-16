//! The typed reading of fsc's arguments
//! ([`borzoi_oracle_harness::fsc_args::FscArguments`]) held to fsc itself on
//! the lines whose reading turns on fsc's option table: a `/`-led line that is
//! no switch (another `/` in it, anywhere after the first), `/X:/path`, which
//! fsc takes as an option only when one of its options named `X` accepts that
//! argument, and as a positional argument otherwise; and, as the other side of
//! that rule, a `/`-led switch (`/out:Other:Part.dll`, no other `/`), which
//! fsc takes as an option whatever its name's length, its argument everything
//! after the first `:`.
//!
//! For every letter, and for `//borzoi-missing.fs` and a `/X:/path` source
//! carrying a trailing quote, and every installed SDK's `fsc.dll`, a response
//! file holds the one line, naming a file that does not exist. fsc's verdict on
//! each is read positively, from a compile that ran to its diagnostics (it
//! exits 1): a line it takes for a source draws "source file could not be
//! found" (FS0225) naming the file it looked for; a line it takes for an
//! option leaves no inputs (FS0207). A report with neither, or a child that
//! did not exit 1, is no verdict and fails the test. The reading must give the
//! line the same role, exactly: the one source, named as fsc names it, or the
//! one option with the line's own name and argument.

use crate::common;

use std::collections::BTreeSet;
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
    /// A source, by the name fsc looks for.
    Source(String),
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
    // Each FS0225 names the file fsc looked for:
    // `Source file '<name>' could not be found`.
    let sources: BTreeSet<&str> = report
        .lines()
        .filter(|l| l.contains("FS0225"))
        .map(|l| {
            l.split_once("Source file '")
                .and_then(|(_, rest)| rest.split_once("' could not be found"))
                .map(|(name, _)| name)
                .unwrap_or_else(|| no_verdict("an FS0225 naming no file"))
        })
        .collect();
    let no_inputs = report.lines().any(|l| l.contains("FS0207"));
    let sources: Vec<&str> = sources.into_iter().collect();
    match (sources.as_slice(), no_inputs) {
        ([name], false) => Role::Source(name.to_string()),
        ([], true) => Role::Option,
        _ => no_verdict("fsc reported neither one source nor no inputs"),
    }
}

/// Our reading's role for `line`, the last of `rsp_text`, whose earlier lines
/// are `leading` options: the one source, or the one option the line spells,
/// `/name:argument` split at its first `:`.
fn our_role(rsp_text: &str, line: &str, leading: usize) -> Role {
    let args = FscArguments::parse(rsp_text).unwrap_or_else(|e| panic!("{line}: {e:?}"));
    let spelt = line
        .strip_prefix('/')
        .and_then(|rest| rest.split_once(':'))
        .map(|(name, argument)| FscOption {
            name: name.to_string(),
            argument: argument.to_string(),
        });
    match (
        args.options.len().checked_sub(leading),
        args.sources.as_slice(),
    ) {
        (Some(0), [source]) => Role::Source(source.clone()),
        (Some(1), []) if args.options.last() == spelt.as_ref() => Role::Option,
        _ => panic!("{line}: read as neither one source nor the option {spelt:?}: {args:?}"),
    }
}

use borzoi_msbuild::observed::host_fs::HostPath;

#[test]
fn slash_led_lines_read_as_fsc_reads_them() {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = host_fs::canonicalize(tmp.path()).unwrap();
    let mut lines: Vec<String> = ('a'..='z')
        .chain('A'..='Z')
        .map(|letter| format!("/{letter}:/nonexistent/borzoi/F{letter}.fs"))
        .collect();
    lines.extend(
        [
            // A switch: no other `/`, a name of more than one letter, an
            // argument holding a `:`.
            "/out:Other:Part.dll",
            // Another `/` straight after the first: no switch.
            "//borzoi-missing.fs",
            // A source fsc names without the quote it trims.
            "/x:/nonexistent/borzoi/Fx.fs\"",
        ]
        .map(String::from),
    );
    let mut failures = Vec::new();
    for fsc in compilers() {
        // How many lines fsc took for a source and for an option.
        let mut roles = [0usize; 2];
        for (i, line) in lines.iter().enumerate() {
            let rsp_text = format!("--target:library\n-o:{}/Out.dll\n{line}\n", dir.display());
            let rsp = dir.join(format!("{i}.rsp"));
            std::fs::write(&rsp, &rsp_text).unwrap();
            let ours = our_role(&rsp_text, line, 2);
            let theirs = fsc_role(&fsc, &rsp, line);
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
