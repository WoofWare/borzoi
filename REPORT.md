# #2463: `OtherFlags` with a switch that starts with a slash

- **Branch:** `claude/slash-switches-2463`, one commit, `7e9725216`, on `origin/main` `9c524b022`.
- **Status:** pushed, ready for Codex's third round. The second round's finding, about a test, is fixed. The code that ships only gains one small function for that test.

## Codex's first round

1. **Cost.** If MSBuild may read the flags in two ways, `other_flags` now gives the arguments of both, one after the other, and doesn't merge them. If the two are the same, it gives one. All three readers only ask if any or all of the arguments are what they look for, so it doesn't matter that some come twice. 10,000 references with a backslash take 79 ms in a debug build, both readings included, and the cost grows with the number of flags, not its square.
2. **The probe for indentation** proved nothing, as Codex said. It now gives the compiler its references and compares each message's severity as well as its code. The file gives FS0058 as an error, with and without our switches. `--strict-indentation-` makes it a warning. If I put that switch on our list, the test fails.
   - **It also hid something:** SDK 11's compiler doesn't have `--strict-indentation` at all (FS0243). The test says so now, and wants at least one compiler that can be made less strict.
3. **`boundaries.tsv`** has a row for `fsc_arguments_diff.rs`.

## `--checked`: a wrong answer, but not in ordinary projects

I built four projects, looked at the code that came out, and asked the server about `+`, `*`, `-`, `(+)` and `int`:

| Project | What the build does | What we say |
|---|---|---|
| nothing set | no overflow checks | `Operators.(+)`, right |
| `CheckForOverflowUnderflow=true` | **no overflow checks** | `Operators.(+)`, right |
| `OtherFlags` with `--checked` or `--checked+` | overflow checks | `Operators.(+)`, `prim-types.fs` line 4595. **Wrong:** it's `Operators.Checked.(+)` |

- **`CheckForOverflowUnderflow` does nothing in F#.** No file of the F# targets in the devshell's SDKs reads it. So only someone who writes the switch into `OtherFlags` is affected.
- The description and go-to-definition are wrong for every operator and conversion that `Operators.Checked` has. The type that we show is much the same.
- **Not in this change.** I ran this on this branch. It doesn't touch how names are found, so I expect the same of `main`.
- **For an issue:** the simplest way out is to decline those names where `OtherFlags` holds `--checked`, which `other_flags` can now tell.

## Where the answers were lost

The symbols side already knew `/define:` and `/d:`. The refusal came from the language-version side (`only_version_neutral_switches` in `sdk_language.rs`), which accepted only a dash. So `/nooptimizationdata` looked like a switch that might change the language. `-d:X` and anything in quotes were refused there too.

## What we do now

`crates/msbuild/src/fsc_arguments.rs` reads `OtherFlags` as the build does, in steps taken from the source of F# and MSBuild: the `Fsc` task splits it and takes out the quotes; outside Windows, MSBuild turns every `\` into `/`; the compiler reads the response file line by line; and its option parser reads each argument. All three readers of `OtherFlags` that decide answers now use it: the symbols, the language version, and the features apart from the version.

- **Prefixes:** `-` before a name of one letter, `--` before a longer one, `/` before both. `/x:a/b` is an option only if `x` is one of the four one-letter options that take a value; otherwise it's a source file. My first version had that wrong, and the comparison below caught it.
- **More switches are known to be harmless:** the short names (`-d`, `-r`, `-o`, `-O`, `-g`, `-i`, `-I`, `-a`) and eleven that `fsc --help` doesn't list, such as `--parallelcompilation` and `--test:GraphBasedChecking`.
- **Still a no:** a response file, a source file, and any switch that isn't on a list.

## How we know

- **`fsc_arguments_diff`:** every combination of 10 prefixes, 10 names, `+`/`-`, and 10 arguments (3,001), against the compiler service's own option parser, **now in both directions**. What we read as an option that the compiler has, it must take for that option and do just that. What it does, we must have read. All agree: 18 define a symbol, 2 name a version, 28 are accepted without an effect that shows, 1,366 are files, and 1,417 are errors for F# too. The other 170 are options written wrongly, such as `--define` with no symbol. They do nothing, and the counts are pinned. With Codex's own mistake planted (`---define:8.0` read as `--define:8.0`), the test fails for 34 arguments.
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
- `--checked` opens `Operators.Checked`, so `+` is another function (see above);
- `--codepage:28591` changes how the source files are decoded. That's #2515.

**Harmless switches that we still refuse** include `--ignorelinedirectives`, `--noconditionalerasure`, `--nodebugdata` and `--alwayscallvirt`. I added two of the likelier ones (`-i`, `--parallelreferenceresolution`).

**Mutations:** fourteen, each caught.

## Checks

**On this commit:** `cargo fmt --check`, clippy on all of both crates, `borzoi-msbuild`'s featureless clippy, and the tests of the argument reader, its comparison and the switches. All passed.

**On `04152bfb8`,** which differs only by that comparison and a function that it uses: `cargo fmt --check`, workspace clippy, `borzoi-msbuild`'s featureless clippy and strict docs, all unit tests of `borzoi-msbuild` (1,692) and `borzoi` (1,265), the 29 integration tests that concern compiler arguments, symbols and the language version, and the hostile library's tests, which check `boundaries.tsv`. All passed.

**On `0b57798`, an earlier version:** every test of both crates, the documentation tests, and `borzoi-msbuild`'s sweeps but for `definitions-soak`, which I stopped.

**Left to CI:** the other integration tests of both crates on this commit, the corpus sweeps, `project-corpus-gate.sh`, and strict docs of `borzoi`.
