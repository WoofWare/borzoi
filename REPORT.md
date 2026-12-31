# #2463: `OtherFlags` with a switch that starts with a slash

- **Branch:** `claude/slash-switches-2463`, one commit, `0da4257bd`, on `origin/main` `7ffdad020`.
- **Status:** pushed, ready for review.

## Where the answers were lost

The symbols side already knew `/define:` and `/d:`. The refusal came from the language-version side (`only_version_neutral_switches` in `sdk_language.rs`), which accepted only a dash. So `/nooptimizationdata` looked like a switch that might change the language. `-d:X` and anything in quotes were refused there too.

## What we do now

`crates/msbuild/src/fsc_arguments.rs` reads `OtherFlags` as the build does, in steps taken from the source of F# and MSBuild: the `Fsc` task splits it and takes out the quotes; outside Windows, MSBuild turns every `\` into `/`; the compiler reads the response file line by line; and its option parser reads each argument. All three readers of `OtherFlags` that decide answers now use it: the symbols, the language version, and the features apart from the version.

- **Prefixes:** `-` before a name of one letter, `--` before a longer one, `/` before both. `/x:a/b` is an option only if `x` is one of the four one-letter options that take a value; otherwise it's a source file. My first version had that wrong, and the comparison below caught it.
- **More switches are known to be harmless:** the short names (`-d`, `-r`, `-o`, `-O`, `-g`, `-i`, `-I`, `-a`) and eleven that `fsc --help` doesn't list, such as `--parallelcompilation` and `--test:GraphBasedChecking`.
- **Still a no:** a response file, a source file, and any switch that isn't on a list.

## How we know

- **`fsc_arguments_diff`:** every combination of 10 prefixes, 10 names, `+`/`-`, and 10 arguments (about 3,000), against the compiler service's own option parser: which are source files, which are errors, which symbol, which language version. None differs.
- **`fsc_defines_grid`:** six new rows, each a real build, all exact: `/define:X`, `/d:X`, `\d:X`, `/nooptimizationdata`, a quoted path that holds `--define:`, and a define after a line break in quotes. The manifest gains those six lines and nothing else moves.
- **`a_feature_switch_doubts_a_trusted_version`:** five new rows, each a real build, for slash switches and quotes that do and don't turn a feature off.
- **`the_unlisted_switches_leave_the_language_alone`:** each graded SDK's `fsc` accepts all the unlisted switches in both spellings, and checks indentation as strictly with them as without.

## What it doesn't do

- A symbol that `OtherFlags` defines still leaves every unknown symbol undecided. We could take it into the list now that we read it.
- `borzoi_msbuild::fsc` (the assembly's name) keeps its own, narrower grammar. It declines a slash.
- I couldn't try FParsec itself, as this session can't fetch other repositories.

## What the subagent tried and found

About 60 values through real builds and 90 through the option parser. It found two holes, both fixed:

1. **`\d:X` defines a symbol on Unix**, as MSBuild makes it `/d:X`. We took it for a file. `main` misses that too. `\langversion:9.0` was the same, and there `main` was right and my first version wrong.
2. **`sub\A.fs //d:X`**, where `sub` is a directory. MSBuild takes the value for a path and turns `//` into `/`. We now give the arguments of both readings. A unit test covers this; no real build in the repository does.

**It also looked at each switch on our lists.** None changes the language version or a feature. Two that were there before change something else, and I left them alone. Each is worth an issue:
- `--checked` opens `Operators.Checked`, so `+` is another function;
- `--codepage:28591` changes how the source files are decoded.

**Harmless switches that we still refuse** include `--ignorelinedirectives`, `--noconditionalerasure`, `--nodebugdata` and `--alwayscallvirt`. I added two of the likelier ones (`-i`, `--parallelreferenceresolution`).

**Mutations:** eleven, each caught.

## Checks

**On this commit, built from its own source:** `cargo fmt --check`, workspace clippy, `borzoi-msbuild`'s featureless clippy, all unit tests of `borzoi-msbuild` (1,687) and `borzoi` (1,263), and 29 integration tests that concern compiler arguments, symbols and the language version. All passed.

**On `0b57798`, the same change before the last rebase:** every test of both crates, the documentation tests and strict docs, all passed. `borzoi-msbuild`'s sweeps passed too, but for `definitions-soak`, which I stopped.

**Left to CI:** `definitions-soak`, `borzoi`'s sweeps, `project-corpus-gate.sh`, and the full integration suites and strict docs on the rebased commit. Codex not run.
