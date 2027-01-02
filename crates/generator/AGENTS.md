# `borzoi-generator`

Paths that start `docs/`, `tools/`, `crates/` or `nix/` are from the repository root; the others are from this crate's directory.

What a source generator and its host say to each other (WoofWare/borzoi#1744): the
`Input` a generator is called with and the `Output` it gives, as types and as bytes.
`docs/generator-protocol.md` is the format, and says what a run of a generator is.
With the `host` feature there is the host's side of one too: `run`, and `Module`, a
generator that is a WebAssembly module.

- **It depends on nothing without `host`**, so a generator that links it links no
  parser. A syntax tree and the file generated are bytes here, as an input that is not F# is:
  `crates/syntax-wire` and `crates/print-wire` read them.
- **A variant is written by its name.** Requests and results are what grows, and what a
  reader has no name for it refuses by that name (`Malformed::Unknown`). It never skips.
- **Any bytes are answered**, and a message is read only where the document's grammar
  has one.
- **The answers have no order.** `Input` holds them by request, so a generator cannot
  see how its host listed them.
- **The document is the authority**, and the tests hold the crate to its table of values and its
  grammar.
- **Upgrading Doggerel never means that someone has to rebuild a generator.** The user asked for this,
  and "What stays the same" in the document is the promise. `VERSION` is one number for all of what a
  generator and its host say: this protocol, the print wire and the syntax wire. "Changing a format"
  below says what to do before you change any of them.

## What a run guarantees

`run` (`src/host.rs`) is given the generator as a function from bytes to bytes, its
parameters, and the files the project declares, with their contents.

- **Determinism.** The file is one value for the parameters and the declared files,
  however the generator cuts its requests into rounds.
- **Replay.** Each call has every answer the one before it had, unchanged. So a run can
  be made again from any call's input, with no host.
- **Containment.** `run` opens no file. A request for an input that is not declared, by
  its name to the letter, ends the run, naming it. A generator never sees a path.
- **A file is only decoded for its syntax tree.** A declared file is bytes. Whether it is F# matters
  when a generator asks for its tree and not before, and a request for its bytes gives them as they are.
- **No symbol is assumed.** If a generator asks for the syntax tree of a file whose conditions ask
  about a symbol that `Declared` gives no value, that ends the run, naming both. Read as undefined,
  it would give a tree that the project's compiler does not see, and what is generated from it can
  still compile.
- **A file that we may read differently from F# is refused.** F#'s lexer skips a `#light` or `#indent` that
  shares its line (#2570) and a `#line` with a digit that isn't ASCII (#2130), and ours gives them to the
  parser. `src/skipped.rs` finds them. Its rule is broad on purpose: it looks only at what follows the `#`.
  So it can refuse a valid file, such as one where the name of a flexible type looks like a directive
  (`#line`, `#ⅠStore`). That is accepted, and an unneeded refusal by this rule is not a finding. But if F#'s
  lexer skips a directive that ours doesn't, and the rule misses it, that is a bug. When our lexer skips the
  directives that F#'s does, delete that file: a refusal then becomes an answer, and no answer changes.
- **Bounds.** A generator that asks only for what it has been given is refused at once,
  and one that is not finished after `MAX_ROUNDS` calls is refused then, whatever the
  last of them asks for. A request for a file longer than `MAX_INPUT_BYTES` is refused too, whether
  it is for the file's tree or its bytes. The only bound on all of a run's answers together is a
  `Module`'s memory. One call is bounded if the generator is a `Module`; a native function that
  loops is not stopped.
- **The edge.** What is given is a tree that `borzoi-print`'s constructors took. One they
  refuse is refused, naming the node.

It needs the print wire's `STACK_BYTES` of stack from its caller.

## What a module guarantees

`Module` (`src/module.rs`) is a generator compiled to WebAssembly, in the interpreter
wasmi. `Module::step` is a function that `run` takes.

- **Its version is known before anything is written.** A module names it in an export
  (`VERSION_EXPORT`). One that names none, several, or one that is newer than `VERSION` is refused.
- **An older version is translated.** `Module::step` takes and gives messages of the newest version.
  For an older module, `src/migrate.rs` takes each message through a `Step` for each version between.
  So `run` and everything after it knows only the newest version.
- **Nothing outside.** A module that imports anything is refused when it is loaded, by the
  import's name. So a generator has no file, clock, network or randomness.
- **Bounds.** A call has `MAX_MEMORY` and `MAX_FUEL`, and is refused past either
  (`Stopped`). They count what the module does, and not time.
- **A function of its input.** Each call has an instance of its own, and the module is
  translated when it is loaded: translated as it is called, a function would take its fuel
  from the first call of it, and a call would depend on the ones before. The tests hold
  a call to the least fuel that it finishes with, by `Module::step_within`, which the
  `test-support` feature adds. Why a call was stopped is a function of its input too, so
  none of the interpreter's own text is in a `Stopped`: some of it numbers the calls.
- **The same on every machine.** A host has 64 bits, or it does not compile: in fewer the
  interpreter refuses a large memory before `MAX_MEMORY` is looked at. The interpreter is built with wasmi's `deterministic`
  feature, which gives every NaN one value, and its stack is its own, not the thread's.

wasmi was chosen over wasmtime by measurement (WoofWare/borzoi#1758): a generator runs
some milliseconds, which is less than compiling it takes.

## What a generator is written with

`author/` (`borzoi-generator-author`) is the library: a generator is a function from what
it is `Given` to an `ImplFile`, which asks for an input as if it were there, and `step` and
`export!` make that what a host calls. It depends on no host. It reads nothing of a syntax
tree: a reader of any type or name in any tree has every place F# writes one to answer for,
so a generator reads those that it copies itself.

`remove-options/` (`borzoi-remove-options`) is the first generator, and does what
WoofWare.Myriad's `RemoveOptions` plugin does. **It gives the plugin's file or none**, but
for the differences that its crate documentation states, which lists what it refuses too. If part of
what it reads is an `Unsupported`, it refuses. `hidden.rs` in its tests simulates a later Doggerel.
**It does not promise that the file compiles.** What it generates may name a type that needs
an `open`, or clash with what the project declares, as the plugin's may, and F# says so of
either; the refusals are not a list of those, and a case of one is no defect. Another
generator for a plugin is another crate beside it.

## What a project generates

`command/` (`borzoi-generate`) is what runs the generators of a project, and the program
`doggerel`. It reads the project's `Manifest`, whose format is `docs/generator-manifest.md`,
gives the text of every output (`generate`), and brings the disk to them (`project.rs`).

**What a project sees of source generation is called Doggerel**: the program, the manifest's
name, and the properties and targets of the MSBuild step. `borzoi` is the language server. The
crates keep its name, which no project sees.

- **A `Manifest` is one that can be run.** Its outputs are in an order in which each comes
  after those that it is made from, and an input that is generated is an `Input::Output`,
  which nothing takes for a file on disk.
- **What is said of a path is said of its text.** An input written as being in the directory
  of the outputs is one of them, or is refused. The reader does not say that another leads
  elsewhere: that is for whoever opens the files to see, and to refuse. It says nothing of
  which spellings a system takes for one, but for the outputs' own, which are of ASCII and
  differ by more than case. No claim is made of Windows.
- **An output is a function of the manifest and of what is in the files it names.** For a generator
  from a package, that means the installed copy of the version that the project last restored.
  `generate` is given those, as `Contents`, and has no way to another. An input that is an output
  is what was just generated for it.
- **A generator is either a file named by its path, or part of a NuGet package.** `packages.rs`
  finds the package using `obj/project.assets.json`, which `dotnet restore` writes, so Doggerel
  doesn't evaluate the project. That file lists the project's package folders: NuGet's main one, then
  any fallback folders. Doggerel trusts the contents of an installed package, as `dotnet restore`
  does, and doesn't compare them with the package's hash.
- **Every installed copy of a generator's package must have the same generator.** Doggerel looks in all
  of the package folders. Each must either have a complete package, or have nothing at the package's
  path, and anything else is an error. The .NET SDK uses the first folder that has the package, but it
  can also remember the folder that an earlier build used (`project.assets.cache`). So Doggerel doesn't
  try to work out which copy the SDK uses, and instead checks that it makes no difference. A state of
  the disk in which NuGet would find a package and Doggerel reports an error isn't a defect. It is a
  defect if Doggerel succeeds with a generator that differs from the SDK's copy.
- **Creating the outputs can't change what was found in a package folder.** If Doggerel finds nothing
  at a path that the run itself could create, that's an error (`Disk::exists`).
- **Each failure is told, once**: by the output, the generator, the input's file and the line,
  and not for an output that only lacks another.
- **What to do is decided first.** `Plan::of` changes nothing, and only `Plan::write` writes.
  So `--check` is the first without the second, and a refusal leaves everything as it was.
- **Each fact about the disk is learned once**, by `Present::look`, and all that touches the
  disk is in `disk.rs`. What is seen there is still true when it is used if nothing but
  another run is at work, since a run takes nothing away; so it needs no lock and no second
  look. For each directory that leads to the outputs, the order of two looks is what makes that so,
  and is said there.
- **Only the last part of `directory` is Doggerel's**, and it's the only one that Doggerel makes. If
  another is missing, that is an error. Of any other directory on the way, such as `obj`, it uses its
  list of names and what is at the name of the next one, and nothing else. So what other programs do
  to their own files there makes no difference.
- **A run that succeeds is one that a check then passes**, here and on a system that tells
  `Gen` from `gen`, as far as the spelling of the outputs and of each part of `directory` goes, and
  permission bits. What of these would keep a check from seeing its answer is an error before
  anything is written, or is put right.
- **It stops at the first step that finds something wrong**, so nothing is owed about what a
  later one would have found (#2299).
- **The MSBuild step only runs `doggerel`.** The step is `msbuild/WoofWare.Doggerel.targets`. A
  project gets it from the NuGet package `WoofWare.Doggerel` (`package/`), or by importing the
  file directly. It passes `doggerel` the path of the manifest and nothing else about the
  project, so building a project generates the same files as running `doggerel` by hand.
- **The package includes the licence notices of everything that is linked into `doggerel`, of the
  F# compiler, and of this repository.** `package/THIRD-PARTY-NOTICES.txt` covers the crates in
  `Cargo.lock` and the Rust standard library. The test `third_party_notices_are_up_to_date`
  generates the expected text from `cargo tree` and the toolchain's copy of the standard library's
  source, and fails if the file needs updating. The Linux programs also contain musl and LLVM's
  libunwind and compiler-rt, whose licences the toolchain doesn't include, so we keep copies of
  them in `package/LICENSE-*`. "Updating Rust" below says how to update those.

## Changing a format

This is about all three formats: the messages here (`docs/generator-protocol.md`), the print wire
(`docs/print-wire.md`) and the syntax wire (`docs/syntax-wire.md`, and each `schemas/*.txt`).

**First, find out whether version `VERSION` has been released.** Version 1 is released once there is a
tag `WoofWare.Doggerel.0.2.N`, for any `N`, or a later one. (0.1 had no versions.)

**If it hasn't been released**, you can change it. Change the document and the code together, then run
the tests in `version_1.rs` with `BORZOI_UPDATE_UNRELEASED_PROTOCOL=1`, and commit the files that this
writes. A new kind of request needs a line in the grammar, a variant in `src/lib.rs`, its two places in
`src/wire.rs`, an answer in `src/host.rs`, and a method in `author/`. In the tests it needs a place in
`request_of`, in the `Plan` of `fixture/`, in `expected` of `run.rs`, which says what the answer must be,
and in the messages of `version_1.rs`.

**If it has been released, it can't change, and you have to add a version.** The tests in `version_1.rs`
then fail for any change to version 1, and updating their files would hide that generators which
people have already built no longer work. (There is one exception. If you only reword a document's
table of values, and no bytes change, then update that digest in `formats.txt`.) To add version 2:

1. Change the documents and the code to version 2, as above. In "Versions" of
   `docs/generator-protocol.md`, say what version 2 changed, and link to the documents of version 1 at
   the tag of the last release that had it.
2. Set `VERSION` to 2. Now `borzoi-generator` doesn't compile until `STEPS` in `src/migrate.rs` has a step
   between versions 1 and 2, and `borzoi-generator-author` doesn't until `export!` exports
   `doggerel_protocol_2`.
3. Write that `Step`. `input` rewrites an `Input` of version 2 as one of version 1, and `output` rewrites
   an `Output` of version 1 as one of version 2. Both take and give bytes.
   - If version 1 has no way to say something, return an error that says what. Never leave it out or
     replace it.
   - For a new kind of request, `output` only has to change the version at the start. So does `input`,
     unless a new kind of value is in the parameters.
   - For a new variant at the end of a union of the print tree, the same is true: a file of version 1
     is also one of version 2.
   - If a node of the syntax wire gains a field, `input` has to take it out of each tree in the
     answers, or put an `Unsupported` there (see below), and put the digest of the older schema at
     the start. Keep a copy of the older schema.
   - A step must keep working when there is a version 3. So it can't use the types of this crate, which
     are always the newest version's. Copy what it needs.
4. Add `version_2.rs`, with files of its own. Move the test of `formats.txt` there, since the documents
   are now version 2's. Keep the other tests and all the files of version 1, and take their messages
   through the step.

`versions.rs` has steps between versions that are made up, which you can use as examples.

**Never leave syntax out without saying so.** A new version of F#, or of the protocol, can express
something that an older version can't. When the host writes a tree for a generator that uses the older
version, it puts an `Unsupported` there (`docs/syntax-wire.md`, "Syntax that the version doesn't
have"). If the syntax itself can't be one, mark the nearest node around it that can, and if there is none
then refuse the file. This is also the rule for:

- a new modifier on an old construct, or a new variant of a value such as `MemberLeading`;
- a field that a node of the syntax wire gains, when its value says something that the older tree
  doesn't;
- a new spelling of a token that is a plain string on the wire, such as `ConstExpr`'s `literal` or
  `LetOrUseExpr`'s `keyword`. An older generator would take the new text for an old one, and no digest
  shows that. So mark the whole expression.

Fill `identifiers` from the tokens, and not from what the syntax means. Then a mistake about the new
syntax can't hide a name.

**These also break generators, and no digest shows them:**

- a constructor in `crates/print` that starts to refuse a tree that it took before. "What stays the
  same" has the only exception;
- a lower limit (`MAX_ROUNDS`, `MAX_INPUT_BYTES`, `MAX_MEMORY`, `MAX_FUEL` and the like), or an update of
  wasmi that counts more fuel for the same work;
- a version of F# that is no longer in `Language`;
- a new meaning for the same bytes.

## Updating Rust

`third_party_notices_are_up_to_date` fails when the devshell's version of Rust changes, because
`package/LICENSE-*` might then be out of date. To update them, find the new version's commit in
`rust-lang/rust` (`rustc -vV` prints it). Then:

1. `src/ci/docker/scripts/musl.sh` at that commit names the version of musl. `LICENSE-musl` is the
   file `COPYRIGHT` from that release.
2. `src/llvm-project` at that commit is a submodule, whose commit is in `rust-lang/llvm-project`.
   `LICENSE-libunwind` and `LICENSE-compiler-rt` are `libunwind/LICENSE.TXT` and
   `compiler-rt/LICENSE.TXT` from there.
3. In `package.rs`, set `RUST_VERSION`, and the version of musl if it has changed. Then run the
   test with `BORZOI_UPDATE_MANIFESTS=1` to update `THIRD-PARTY-NOTICES.txt`.
4. On a Mac, run `nix build .#doggerel-linux-x64 .#doggerel-linux-arm64 .#doggerel-osx-arm64`
   (`doggerel.yml` also builds them for any pull request that changes `flake.lock`). A build fails
   if the toolchain has gained or lost an object file or a static library for that target. If that
   happens, find out which library the file belongs to, and whether it is linked
   into `doggerel`. Then update the list in `flake.nix` and the package's licences.

## Releasing

The workflow `.github/workflows/doggerel.yml` releases the package `WoofWare.Doggerel`. Nothing
starts a release automatically. To release the latest commit on `main`, choose "Run workflow" there.
The workflow:

1. builds `doggerel` on each platform, and packs the package;
2. runs the tests in `package.rs` on each platform, using that package;
3. creates a tag, publishes the package to nuget.org, and creates a GitHub release.

The version comes from the source.
[Nerdbank.GitVersioning](https://github.com/dotnet/Nerdbank.GitVersioning) takes the first two numbers
from `package/version.json`. The third is the number of commits, since those two were last changed,
that changed something in `pathFilters`: what the package is made from. A test in `package.rs` checks
that the list is complete. Away from `main`, versions end with the commit, as in `0.2.1-g1a2b3c4d5e`,
and can't be released.

**The first release with a version of the protocol freezes that version** ("Changing a format"). So
check that it is what you want to keep before you release it.

Each version can only be released once:

- If a job after `Tag` fails, use "Re-run failed jobs". If only the last job fails, the package is
  already on nuget.org, and only the GitHub release needs attention. If there is a draft release for
  the version, delete it and re-run the job. If the release is published and has the package, nothing
  is missing.
- If the job `Tag` fails because the tag exists, this version has already been released, or a run has
  tried to. Go back to that run. If you can't re-run its jobs, give up on that version: increase
  `version` in `version.json`, and release the commit that does so.
- If `Tag` fails for another reason, or an earlier job fails, nothing has been released. Re-run the
  job, or start a new run.

Running the workflow on another branch does the first two steps and publishes nothing. So does a
pull request that changes how the package is built.

To run the tests on an existing package, set `DOGGEREL_RELEASE` to a directory laid out as the
comment on `RELEASE` in `package.rs` describes.

## Its tests

They are in `borzoi-cst`'s test binary, `generator`, beside those of the two wires.
This crate has none of its own, and CI's job for `cst` runs them. `schema.rs` there
reads the grammar out of the document and encodes, decodes and draws from it with no
type of this crate. `run.rs` holds the loop to a small closed language of generators,
whose answer it computes with no loop. `fixture/` is that language, one generator that
does what its parameters say, and `module.rs` builds it as a module and holds that to the
native one, call by call. The devshell's toolchain has the target. `author.rs` is what a
function written with `author/` does as a generator.

`version_1.rs` holds version 1 to the files in `version_1/`: a generator that was built as a module, with
what it generates; messages with every kind of request, result and value; and a print tree of every
form. `versions.rs` runs generators of older versions, which it makes up, through their steps.

`remove_options.rs` holds that generator to the file that the plugin wrote for
WoofWare.Myriad's own test, at the pinned commit; to a reference that writes the plugin's
text for drawn files; and to F#'s checker, which takes what is generated beside its source.

`manifest.rs` writes out drawn manifests and reads them back, and holds paths to the standard
library's reading of every short text. `generate.rs` holds every output of drawn projects,
whose generator is the fixture as a module, to a recursion that knows no order. `command.rs`
runs the command on a disk that has each file and directory it looks at, and each directory on the
way to the outputs, in every state of `hostile::fs`, and makes another run between any two times that one touches the disk.
`package_folders.rs` does the same for three package folders. Whenever Doggerel succeeds there, the .NET SDK
has to use a package with the same generator. `step.rs`
uses `dotnet` to build projects that import the MSBuild step directly, starting from a clean
checkout. `package.rs` does the same for projects that reference the NuGet package, which it
packs and restores first.

`crates/msbuild/tests/all/doggerel_step_diff.rs` compares `borzoi-msbuild`'s evaluation of a
project that uses the step with real MSBuild's.

```sh
nix develop -c cargo test -p borzoi-cst --test all generator::
nix develop -c cargo clippy -p borzoi-generator -- -D warnings  # as a generator builds it
nix develop -c cargo clippy -p borzoi-generator-fixture -p borzoi-remove-options --target wasm32-unknown-unknown -- -D warnings
```
