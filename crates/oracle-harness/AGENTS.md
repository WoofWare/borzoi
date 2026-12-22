# `borzoi-oracle-harness`

Paths that start `docs/`, `tools/`, `crates/` or `nix/` are from the repository root; the others are from this crate's directory.

Test-only. `BatchChild`:
a *resident* oracle (`fcs-dump …-batch`, `msbuild-condition-oracle`,
`nuget-oracle`) driven as a lock-step request/response loop, so .NET startup is
paid once per test binary rather than once per case. A wedged or crashed oracle
is killed, respawned and the request retried, then panics — bounded and loud
beats silent and forever. Builds on `borzoi-spawn`. Also `manifest`: the
exact per-item pin a deterministic corpus gate compares its run against (a
sorted line per item, a line diff on any movement, `BORZOI_UPDATE_MANIFESTS=1`
to regenerate) — the replacement for one-sided count ratchets — and
`corpus_key`, the host-independent spelling of a corpus file and position in
an entry (Nix's macOS `~nix~case~hack~` suffix decoded). And `nuget_oracle`,
the `tools/nuget-oracle` driver, which lives here because both
`borzoi-nuget`'s differentials and the LSP's restore-graph oracle drive it.
And `xml_pump`: every short element path of an XML input repeated thousands
of levels deep, run on a 2 MiB stack. `roxmltree` (≥ 0.21.2) parses
iteratively, so a deep file overflows only through a walk of ours that
recurses per element; `borzoi-msbuild`'s `xml_nesting_pump` and
`borzoi-nuget`'s `dgspec::xml_nesting_pump` hold every reader of untrusted
XML to that without naming the recursive paths. A new reader belongs in one.

And `msbuild_oracle::fsc_args`, what fsc is really handed: it runs a real
`dotnet msbuild -nodeReuse:false -restore -t:Build` on a project where it
lies (hand it a fixture of its own), with `tools/msbuild-condition-oracle`'s
`FscArgsLogger` attached, and reads each `Fsc` invocation's response file
off the command line the task logs (its reported items unescape `%XX`, turn
`\` into `/` and leave out `--refout:`), parsed into a typed
`fsc_args::FscArguments` (a terminal option, `--version` and the like, yields
no assembly). A real build, not an imitation of one: an in-process imitation
(its own restore, its own target list, references left unbuilt, the compiler
skipped) differed from the CLI in each of those, in review after review.
Its domain is a build that does not read the process's command line, where
the logger shows. That is stated, not checked: a check against a second,
uninstrumented build kept missing what it did not know to compare, so it was
deleted, and the trees the differentials generate hold it by grammar (no
property function, no build code), which the generators assert. Callers set
globals and environment variables only through `BuildInputs`, which refuses
names that choose the toolchain, the compiler, the restore or MSBuild's
machinery. The build's own environment is closed too: a `BuildEnvironment`
carries only `BUILD_ENVIRONMENT_NAMES`, and the caller hands it to every
build, probe and host lookup (`msbuild_command`, `fsc_args`'s request,
`msbuild_user_extensions_path`, `dotnet_host`). The harness reads no
variable of its own process for a build: the crate's `clippy.toml` bans
`std::env`'s readers (by resolved path, so no import or alias hides one), and
each deliberate read that is not a build's (a tool's selector, where the
oracle's own scratch files go) carries an `allow` with its reason. So the
caller decides what a build inherits (the differentials pass their process's
`std::env::vars()`). Every build starts from
`msbuild_command`, which launches the .NET host itself rather than a
`dotnet` on `PATH` (the devshell's is a bash wrapper, which rewrites `PWD`,
`OLDPWD` and `SHLVL`), so the build sees exactly the variables it is handed. `borzoi-msbuild`'s
`fsc_args_oracle_calibration` holds the reading to real compiling builds
(the arguments `-getItem` reports, and the file fsc writes).

## Fixture files

`fixture_store` writes the source files tests hand an oracle under
`$HOME/.cache/borzoi/fixtures/`, named by their contents, so a question is
asked under the same paths in every run, process and worktree
(`docs/oracle-answer-cache-plan.md` says why that matters). A single file is
`files/<prefix><digest>.<ext>`, all of them in one directory, because FCS
resolves a script's SDK once per directory by running `dotnet`; a tree has a
directory of its own, `<digest>/`. Each is checked against its contents every
time it is handed out, and a mismatch panics. Fixtures are shared, so a test
never deletes one; an open store holds a shared lock, and opening one while no
other is open removes what no one has asked for in a week.

## The sandbox

`sandbox` starts a child under macOS's `sandbox-exec`, confined to a
`Policy`: trees, files, metadata-only paths and programs it may read, and
carve-outs it may not. The deepest entry that covers a path decides
(`Policy::permits`), and `Policy::profile` renders the rules shallowest
first so that the sandbox, which applies the last rule that matches, decides
the same. `tests/sandbox.rs` holds the real sandbox to `permits` over
generated policies, and pins each fact about the sandbox that rests on: it
judges the path an access resolves to (a link's node and target both, a
firmlinked or recased spelling as the path it names), it does not judge a
path that does not exist, though a rule written for it applies once it does,
and it kills the process that makes the access, which that process's parent
may survive. It also judges a descriptor that cannot read (a stream
redirected to a file for writing) by its file's path, and `bash` inspects
its streams as it starts, so a child gets streams of the sandbox's own. A
policy entry must exist and be spelt as the sandbox judges it
(`sandbox::judged`, the kernel's own spelling, which `canonicalize` is not),
or it is refused when added; only an absent firmlink is carved out as spelt.
A file with more than one name (a hard link) is refused too: the kernel
reports it by whichever name was looked up last. Each child has a directory
of its own, its working directory and `TMPDIR`, which no other child of the
sandbox may read, and an environment of that `TMPDIR` alone. A child is
started only by `Sandbox::run`, which waits for it and captures its output.
A `Program` entry lets a child start its program, a script of a test's own
included: the entry also grants the metadata of the link at the root
through which the program is reached too (`/tmp`), which a file's first
start after it is written reads. A script's interpreter needs an entry of
its own, and what a binary's loader reads the policy grants as any read.
Off macOS a `Sandbox` cannot be made. Writes, the network and inter-process
communication are not confined.

## The temporary directory

`temp_root` checks that the temporary directory has none of the names in
`temp_root::SEARCHED_NAMES` in or above it. The .NET host, MSBuild and NuGet
each read such a file above a project, and so do the real `dotnet` processes
a test starts, which no bound in our code reaches: decoys in `TMPDIR` changed
273 tests' answers (#1193). The library unit tests of this crate and of each
package that depends on it have a sentinel test,
`temp_root_holds_no_searched_file`, and an unfiltered `cargo test -p` runs
those first, so a run in such a directory fails the sentinel, naming the
file. The `tests/all` binaries of `borzoi`, `borzoi-msbuild`,
`borzoi-assembly` and `borzoi-sema`, which make trees under
`CARGO_TARGET_TMPDIR`, check that directory the same way, in a test
`target_tmpdir_holds_no_searched_file` whose failure names the file and
`CARGO_TARGET_DIR`. `temp_root`'s module documentation lists what is not
claimed: a run that selects targets or filters tests, a package that comes
to depend on the harness and has no sentinel yet (#1456), names beyond the
list (#1441), roots at a literal path or chosen by a selector variable, and
`.git`, which the target directory always has above it. The list holds every
name `borzoi-msbuild`'s evaluator probes above the trees of the two fixture
projects in `every_name_probed_above_the_tree_is_a_searched_name`, which checks
it, and not a name that a project's own `GetDirectoryNameOfFileAbove` or
`GetPathOfFileAbove` call supplies. It also holds the SDK targets'
`.editorconfig` and `.globalconfig`, which the fixture store does not search
for above `$HOME/.cache`.

## A test binary's unwind tables

`unwind_table` reads a Mach-O image's compact unwind table and its
`__eh_frame` for one fault: an entry that sends libunwind to the wrong place
in `__eh_frame`. A compact entry has 24 bits for the offset of its function's
FDE, so past 16 MiB a linker must leave the offset out; ld64 through 956.6,
nixpkgs' Darwin linker, writes the low 24 bits instead, and a panic unwinding
through such a function can die of `SIGSEGV` in libunwind, in whichever test
the binary's layout picks. rustc gives nearly every function of an
unoptimised arm64 build an FDE, so a large test binary gets there:
`borzoi-cst`'s has 21 MiB. So on macOS the devshell's cargo links with LLVM's
lld (`darwinLinker` in `flake.nix`), which leaves the offset out.

Each crate's `tests/all` binary, and this crate's unit tests, have a test
`this_binary_unwinds`, which reads the tables of the image the process is
running and fails naming the cause; it checks nothing off macOS. It is a
diagnosis, not a guard that reports first: it is one test among the binary's,
so another can die of the fault before it runs. A bare `SIGSEGV` from a test
binary on macOS is answered by running it alone:
`cargo test -p <crate> --test all this_binary_unwinds`. The module
documentation has the mechanism and the rest of what is not claimed (that an
entry with no offset has an FDE to find; a test binary outside `tests/all`).

## Hostile values

`hostile` holds the strange values every generator should search, once, by the
kind of input (`hostile::Kind`: file names, path spellings, file-system states
and changes, property values, XML spellings, environments, working
directories, wire requests, source text). Each kind has a typed alphabet whose
entries carry a `Dimension` (the family: a switch-shaped name, a FIFO, an
option behind an escaped line break) and the reason the value is hostile.
`hostile::fs::HostileFs` makes every file-system state, writes nothing outside
its tree however a path is spelt, and reports, never skips, a state the
platform cannot make.

A harness enumerates the alphabet and mixes it into its own values in one
case in `hostile::RATE`, and records each drawn value where it reaches the subject in
a `Census`, opened through `hostile::coverage::open(file!(), …)`
(`hostile::source::sweep` does both for a subject that reads one text). A declared
dimension that never reaches the subject fails the test, as does an excluded
one that does and a census dropped without `finish`. Only a refusal that shows
the platform makes no value of a dimension excuses it
(`Unmakeable::excuses`). What each census owes, and what it excludes with the
reason, is pinned in `crates/<crate>/tests/manifests/hostile/<census>.txt`, the
same on every platform. Every census manifest is keyed, so the root
`.gitattributes` names each by its literal path with `merge=borzoi-manifest`;
`hostile::coverage`'s `every_census_manifest_goes_to_the_merge_driver` fails,
naming the line to add, on a declared census whose manifest it does not name.

`src/hostile/boundaries.tsv` lists the generative differentials and
perturbation sweeps under `crates/` with the kinds each draws or the reason
none applies: every file a token scan takes for a generator (a proptest
strategy, one of the hand-rolled random number generators, a shared
perturbation engine, a telling file name), and the table-driven grids, which
have no such marker and are added by hand. `hostile::coverage`'s test fails on
a scanned generator with no row (CI runs it ungated, in the lint job). A row
marked `pending` is a harness that predates the library and that a retrofit
has yet to reach; `coverage::PENDING_BACKLOG` caps their number, so a new
generator cannot take the status. A pull request that changes the table only
by its rows runs the jobs of those rows' paths rather than every job
(`tools/ci/detect-changes.sh`), so the lint job's ungated `hostile::` run is
what holds the table as a whole.

`src/hostile/seed.tsv` maps the 200 review findings the library was built from
to the dimension that generates each, or the reason none does, and to what
became of it.

Known and out of scope for the library itself, so a review finding of the kind
is closed:

- The alphabets and the hand-added grid rows are incomplete by design, and
  grow when a harness or a finding needs a value.
- A special file the platform refuses at one path (a sandbox's policy, say)
  excuses its dimension for that run, though another path might have taken
  it. CI's runners refuse none, so the census there is exact.
- `coverage::PENDING_BACKLOG` caps the pending rows by count, not by path.
- The table's check ties a `draws` row to a file that uses the library and
  names its census. That the census is opened is for its manifest and the
  harness's own test to show.
- A seed row's outcome is checked against the kinds its census declares, not
  against the dimensions the census's manifest pins as owed.
- A spelling that looks like a Windows path is handed to the subject and not
  resolved. `spelling::resolve` compares canonical paths, so a hard link to
  the file is another file to it.
- The fixture's own names are not names a harness can ask for: `linked` at
  the tree's root, and `b` under the far link, which its `..` spelling then
  finds.

## Working here

Iterate with `nix develop -c cargo test -p borzoi-oracle-harness`; the repository's root `AGENTS.md` has the pre-push gate.
