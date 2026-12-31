# How a project declares its generated files

A design for WoofWare/borzoi#1760 (the manifest and the command) and
WoofWare/borzoi#2267 (an optional MSBuild step). It has had one independent review, by
Codex, which changed much of "Proposed"; what was not taken from it is at the end, with the
reasons.

## The problem

borzoi can run an F# source generator. Nothing lets a project use one: the host is a
library that only tests call. A project needs to say which generator writes which file
from what, and something has to run it.

The first consumer is WoofWare.Myriad, whose plugins these generators replace. Its own
test project has 18 generated files at the pinned commit, all committed, and its CI runs
`fantomas --check .` over the repository. One output is made from another there:
`swagger-gitea.json` gives `GeneratedSwaggerGitea.fs`, which gives
`Generated2SwaggerGitea.fs`. The directory also holds a committed `Generated.fs` that no
item of the project names.

## What exists

- **A generator is a pure function**, from its parameters and the answers it has so far
  to one of: a request for more, a finished file, or a refusal
  (`docs/generator-protocol.md`). It is a WebAssembly module with no imports, so it
  reaches no file, clock or network. Memory, instructions and rounds are bounded.
- **The host answers requests from declared files only.** `run` in
  `crates/generator/src/host.rs` takes the module, its parameters (which it does not
  check), the declared files by the names that the generator has for them, and what each
  conditional compilation symbol is. A request for a file that is not declared ends the
  run, naming it.
- **There are two kinds of request:** the syntax tree of an F# file, at a language version
  that the generator chooses, and the bytes of any file (#1762). Another kind is planned, for
  typed information about the project (#1763).
- **A generator returns a tree and not text.** borzoi prints it. The tree has no
  comments. The printer is meant to be plainly correct and not readable. This is what
  `RemoveOptions` gives for WoofWare.Myriad's own example:

  ```fsharp
  namespace ConsumePlugin
  [<RequireQualifiedAccess; CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]
  module RecordType =
    type Short = { A : (int); B : (string); C : (list<(float)>) }
    let shorten ((input) : (RecordType)) = (({ A = ((input.A) |> (Option.defaultWith (RecordType.DefaultA))); B = (input.B); C = (input.C) }) : (Short))
  ```

- **One generator exists**, `RemoveOptions` (`crates/generator/remove-options`). It has one
  input, which it calls `source`, and no parameters.
- **The message formats have a version**, and a newer host runs the modules of an older version
  (`docs/generator-protocol.md`).
- **borzoi's language server evaluates a project without running its targets.** So it does
  not see a `Compile` item that a target adds during the build.

## Decided

By the maintainer, on 2026-12-27:

1. A project does not declare this through Myriad's metadata.
2. The declaration is static, and is read without MSBuild.
3. Committing the generated files is optional. The maintainer prefers to commit them, so
   that a forge can search them, and wants not committing them to work as well.
4. An MSBuild step that runs the generators is supplied. No project has to use it.
5. `--check` compares bytes, and generated files are left out of Fantomas.
6. All of a project's generated files are in one directory, which holds nothing else.

Decision 2 is about how the manifest is found and read. It does not say that generation
never looks at a project: a request for typed information (#1763) will have to.

Also settled, in #1744: generators stay pure and sandboxed, and a generator can be given
several inputs, including ones that are not F#.

## Proposed

### The manifest

`Foo.fsproj.doggerel.toml`, beside `Foo.fsproj`, whose name says which project it is for:

```toml
version = 1
directory = "Generated"

[symbols]
DEBUG = false

[[output]]
file = "Record.fs"
generator = "generators/remove-options.wasm"

[output.inputs]
source = "RecordFile.fs"
```

This much is built, and `docs/generator-manifest.md` is the format.

| Key | Meaning |
| --- | --- |
| `version` | The manifest's format. Any other is refused |
| `directory` | Where every output is, such as `Generated` or `obj/Generated`. Nothing else may be in it |
| `symbols` | What each conditional compilation symbol is taken to be |
| `file` | An output, by its name in `directory` |
| `generator` | The module, by path or as part of a NuGet package (#2307) |
| `inputs` | Every file the generator may ask for, each by the name the generator has for it |
| `parameters` | Optional table, handed to the generator as it is (#2308) |

Paths are relative to the manifest and use `/`. An unknown key is refused, and so is an
output named twice.

**An input has a name of the generator's** (this much is built). `RemoveOptions` asks for
`source`, and which file that is stands in one place. A generator never sees a path.

**A symbol that is not in the manifest is refused, not undefined.** The preprocessor
reports every symbol that it asked about (`Preprocessed::queried_symbols`), so the host
refuses an input that asks about one with no value here, naming both (this much is built).
`COMPILED` is true,
as F# has it for a compiled file. Without this, a record's field under `#if COMPILED` is
silently missing from what is generated, and the project still builds.

**The project lists each output as an ordinary `Compile` item**, `Generated/Record.fs`, by
hand. F# compiles files in the order the project lists them, so the project has to say
where the file goes, and any tool that reads projects sees it.

### Why a directory

Without one, renaming an output leaves the old file on disk. The project still compiles it,
and every check passes over stale code. With one, a file in `directory` that is no output is
an error, for `generate` and for `--check`, naming it. `borzoi generate` removes nothing by
itself. It is also one line in each of `.gitignore`, `.fantomasignore` and `.gitattributes`.

The cost is that a project moves its generated files once. Its files need not be next to
each other in the compile order: Rider does not mind, and Visual Studio is not a concern
(maintainer, 2026-12-27).

### The command

Both forms first compute every output, as a map from path to bytes. An entry whose input is
another's output is given the bytes just computed, and never what is on disk.

- `borzoi generate` writes the outputs whose bytes differ, each by replacing the file.
- `borzoi generate --check` writes nothing, and fails naming each file that is missing,
  differs or is unexpected.

An output is UTF-8 with no byte-order mark, and its lines end in a line feed. What holds:

- The result does not depend on the order of the entries, nor on what is in `directory`.
- `--check` passes after `generate`, and a second `generate` writes nothing.
- A refusal, or a cycle, is found before anything is written, and leaves every file as it
  was. A disk that fails half way may leave a mixture, and running it again is the remedy.

The output depends on borzoi's version, since borzoi prints it. So a project that commits
pins its borzoi, and upgrades it with a commit that generates again.

### Committing

It is not in the manifest: a project that does not commit has `directory` in `.gitignore`, or puts
it in `obj`, which is usually there already.

| | Committed | Not committed |
| --- | --- | --- |
| After changing an input | `borzoi generate` | The same, or a build with the MSBuild step |
| In CI | `borzoi generate --check` | `borzoi generate` before the build, or the MSBuild step |
| A fresh clone, before anything runs | Complete | Files missing: editors report errors |

A project that commits some of its outputs runs `borzoi generate` and then
`git diff --exit-code`.

Searching on GitHub works for most committed output. GitHub leaves out code it takes to be
generated, but its rules (Linguist's) know no F# file by its text, so only marking the
directory `linguist-generated`, or a name like `__generated__`, would do that. It leaves out
files over 350 KiB, which one of WoofWare.Myriad's is, and files with more than one line over
4096 bytes. Of four of WoofWare.Myriad's larger files, printed as borzoi prints, none has
two such lines. GitHub does cut a line short after 1024 characters, and three of the four
have a longer one. Shorter lines are worth having, and wait for a printer meant to be read.

### The MSBuild step

An optional package whose target runs `borzoi generate` before the compiler. It passes no
MSBuild property, item or symbol, so a file is the same whether the step or a person made it.

Running before the inner builds of a project with several target frameworks is not enough:
`dotnet build -f net8.0` skips that. Both ways in go through one target, which MSBuild runs
once. Two builds started at the same time are not one build, so what replaces a file has to
stand another doing the same.

The language server stops being certain which compiler a project uses when it has build code
from outside the SDK (`project_compiler` in `crates/lsp/src/sdk_language.rs`). Our own step
is such code, so what it costs is measured, and either accepted or taught to the server.

### Later

- **Typed information (#1763).** What a name resolves to depends on the references, the
  target framework and the files compiled before the output. Such a request is answered for
  a stated evaluation of the project, and from the files before the output alone, or a
  generator could see its own last result.
- **A check that the project lists each output**, which has to read the project. So it is a
  command of its own.
- **The language server generating a missing file in memory.** The module is sandboxed. What
  reads the manifest is not: it opens the paths it finds there. That needs rules of its own
  before a server acts on a repository that someone has just opened.
- Modules from a package, inputs found by pattern, and a printer meant to be read.

## Rejected, and why

- **MSBuild items of our own.** One place in place of two. But their meaning needs an
  evaluation (conditions, properties, imports), which decision 2 rules out.
- **The recipe in the generated file's header.** No second file. But the configuration is
  then in comments, in a file that is overwritten, and parameters are awkward.
- **Files added to the compilation during the build**, as C# generators do. Never stale.
  But F# needs a place in the file order, and tools that do not run the build cannot see
  the files.
- **Comparing syntax trees in `--check`**, to let Fantomas reformat. Differences that look
  redundant change what F# compiles, so a comparison loose enough to be useful would have to
  be proved right.
- **Several generators for one file.** A generator returns a whole file, and joining two
  needs rules for namespaces, clashes and order. One generator can do both jobs.

## From the review, and not taken

- **Not committing as the recommended way.** The tool treats both alike. The language server
  cannot see a file that is not there, so today committing also works better with it.
- **Choosing which outputs `--check` looks at.** `git diff --exit-code` already does it.
- **Limits on what a whole manifest may use, and rules for where inputs may be, before the
  command ships.** Running the command is a person's choice, as building the repository is,
  and a build can already run anything. Outputs are kept in their directory. The rest
  belongs with the language server, which acts unasked.
