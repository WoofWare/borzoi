# The manifest of a project's generated files

A project says which files are generated, and how, in a manifest beside it. That of
`Foo.fsproj` is `Foo.fsproj.doggerel.toml`. It is [TOML](https://toml.io), and what it means
needs no evaluation of the project. `docs/source-generation-manifest-plan.md` is the design,
and says why it is so. What a project sees of source generation is called Doggerel.

**The format is not promised yet**, as the formats that generators speak are not
(`docs/generator-protocol.md`).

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

## The keys

A key that is not here is refused, and so is a value of another kind than its key's.

| Key | What it is |
| --- | --- |
| `version` | This format's version, which is 1. A manifest of another is refused, whatever else it holds |
| `directory` | The directory, beside the manifest, that every generated file is in. It holds nothing else |
| `symbols` | Optional. For each conditional compilation symbol, whether it is defined |
| `output` | Any number of generated files |

`COMPILED` is defined in every file that F# compiles, and is not given in `symbols`. An input
that asks about any other symbol that is not given is refused when it is read.

Of each `output`:

| Key | What it is |
| --- | --- |
| `file` | What it is called, in `directory`. No two outputs are one file |
| `generator` | The WebAssembly module that makes it (`docs/generator-protocol.md`): its path, or `{ package = "…" }`, the NuGet package that has it |
| `inputs` | Optional. Each file that the generator may ask for, by the name that the generator has for it |
| `parameters` | Optional. A table that the generator is given, whose keys are its own. It is empty if it is not here |

`parameters` holds text, whole numbers of 64 bits, `true` and `false`, lists and tables, at most
64 deep. A number with a point, `inf`, `nan`, and a date or a time are refused: a generator that
needs one takes text. The order of keys means nothing, and what a key means is the generator's
to say. For example:

```toml
[output.parameters]
types = ["InnerType", "JsonRecordType"]
```

## Paths

`generator` and `inputs` are paths, relative to the manifest. The parts of one are separated
by `/`, and none is empty or `.`. It may start with `..`, any number of times, and holds `..`
nowhere else. It holds no `\` and no control character. One longer than 1024 bytes is refused,
and a system may not open one that is shorter. The systems this is for are Linux and macOS.

`directory` and `file` are names, and not paths: **every generated file is in one directory
beside the manifest, and in none within it.** A name is made of ASCII letters and digits, `_`,
`-` and `.`, does not start with `-` or `.`, and is of at most 255 bytes. A `file` ends in
`.fs`. The names of two outputs differ by more than the case of a letter, since some systems
take those to be one.

## A generator from a package

`generator = { package = "Some.Plugin" }` is the generator of a NuGet package that the project
has restored. A package has one, at `doggerel/generator.wasm`.

It is found by `obj/project.assets.json`, beside the manifest, which `dotnet restore` writes.
So its version is that of the project's `PackageReference`, as it was last restored, and is
nowhere in the manifest; and nothing is asked of MSBuild. The manifest of `Foo.fsproj` has to
be named `Foo.fsproj.doggerel.toml`, and that file has to be of a restore of `Foo.fsproj`: two
projects in one directory write over each other's.

It is an error if the project is not restored, or if the package is not among those that it
has, directly or by another; is there at two versions, for two frameworks; or has no generator.
A project that keeps `obj` elsewhere is not read.

The name is words of ASCII letters, digits and `_`, with a `.` or a `-` between each two, and is
of at most 100 bytes, as NuGet has it. The case of its letters does not count.

## An output made from another

An input whose path starts with that of `directory` is another output, and is named as the
outputs are, with `directory` before it: `Generated/Client.fs`. One that is no output is
refused, and so is a generator whose path starts so. The input's contents are what is
generated for it, and not what is on disk.

Any other input is a file to be read. One that leads into `directory` all the same, by a link,
by leaving the project and coming back, or by a spelling that the system takes for the
directory's, is refused when it is read.

The order of the outputs means nothing. One that is made from itself, through any number of
others, is refused.

## The command

`doggerel MANIFEST` generates every output of the manifest, and writes those that are
not on disk as they are to be. `doggerel --check MANIFEST` writes nothing, and fails
naming each output that is missing or differs.

It works in steps: the manifest, what is on disk, the inputs and generators, generating, and
comparing. **It stops at the first step that finds something wrong**, and nothing is written
unless every step finds nothing. Comparing names every file in `directory` that is unexpected
or no ordinary file, and then, with `--check`, every output that is missing or differs. The
inputs and generators that cannot be read are told together, and so are the outputs that
cannot be generated. Any other step tells the first thing that it finds.

- **What is in `directory` and is no output is an error**, with `--check` and without, and is
  not removed. An output that is renamed leaves its old file, which the project may still
  compile. Any directory in it is an error, and so is a link in an output's place. What has a
  name that starts with `.` is not looked at. **A file there that has an output's name is taken
  for an older one, and is written over**, whoever wrote it.
- **`directory` is a directory beside the manifest, and no link to one**, and is spelt on disk
  as in the manifest. Another spelling, which macOS takes for it and Linux does not, is an
  error. The one that holds the manifest has to be one that can be listed, to see that.
- **A directory is one manifest's.** Two that name one directory each find the other's
  outputs there, or write over them.
- **What is as it is to be is not touched**, so a build after it has nothing to redo. What is
  written is written whole: another file beside it takes its name. So it has the permissions
  of a new file, and is no longer a hard link of another. Its owner may read and write it, and
  use `directory`, whatever the umask is; access control lists are not looked at.
  A run that is killed may leave the file that it was writing beside an output, whose name
  starts with `.doggerel-`, and it may be deleted. A loss of power soon after a run may undo
  some of what it wrote, which a check then says.
- **If one cannot be written, those before it are**, and are said, and running again writes
  the rest. `directory` may have been made, and that is not said.
- **Two runs of one manifest at once, over the same inputs, both succeed.** A check meanwhile
  may fail, and so may a run whose other makes `directory` with a umask that keeps it from its
  own owner. Nothing else is to move or change the project's directories during a run.
- **An output is UTF-8** with no byte-order mark, and its lines end in a line feed. A
  repository that commits outputs, and has Git change the ends of lines, says `eol=lf` of
  `directory` in `.gitattributes`.
- An input or a generator that leads into `directory` is refused, however its path is spelt,
  and so is a manifest that is a link into it. Any other is found as the system finds it:
  macOS takes `r.fs` for a file `R.fs`, and on Linux there is none.

It ends with 0 if all is done, 1 if anything is an error, and 2 if it is not told what to do.
What it writes is said on standard output, and errors on standard error. A path in an error
has its unusual characters escaped as Rust escapes them, and `\` as `\\`, so no two are said
alike; but where the manifest is no TOML, or has a value of another kind, its own line is
shown as it is.

## In a build

Each generated file is a `Compile` item, which the project lists as any other. A project that
commits them needs nothing more. The package `WoofWare.Doggerel` (`crates/generator/package`)
has `doggerel` for Linux (x64 and arm64) and macOS (arm64), and an MSBuild step that runs it. A
project that refers to the package has its files brought up to date as it is built, so it need
not commit them.

- **The program is the package's**, for the system that the build runs on, unless the property
  `DoggerelCommand` is the path of another. On a system that the package has none for, that is
  an error. NuGet lets only the user who restored a package run what is in it: a build by
  another is an error that names the program.
- **A project may keep its builds from it**, with `DoggerelGenerateOnBuild` set to `false`.
  `dotnet build -t:DoggerelGenerate` generates then, and compiles nothing.
- **It runs the command before the compiler, and does nothing else.** The command is given the
  project's manifest, and no property, item or symbol of the project; so a file is the same
  whether the build made it or a person did.
- **What the command says is wrong is an error of the build**, and the compiler is not run. It
  is an error by its first line, where it has several: the others are in the log. A command
  that cannot be run is an error that names it. Where the project's path has a `:` in it,
  MSBuild may not take what the command says for an error: the build fails all the same, by an
  error that says only that the command did, and the rest is in the log.
- **It runs for each framework that is built**, perhaps at once, and in each build. A run that
  finds all as it is to be touches nothing, and so nothing is compiled again. (Where two first
  write a file at once, the next build may compile some frameworks again.)
- **`DoggerelCommand`, if it is set, is a path**, relative to the project's directory. A name
  alone is a file there, and is not looked for on `PATH`. What is there is taken to be
  `doggerel`: an empty file is refused, and nothing is claimed of one that is damaged in
  another way.
- **An editor's build runs it too**, that asks what the compiler would be told and does not run
  it. So a clean checkout has its files once an editor has opened the project. If the command
  refuses, the editor is not told what the compiler would be, until that is mended.
- `dotnet build -t:DoggerelCheck` runs the command of a project once, with `--check`. A project
  of several frameworks has none there, unless one is given with `-f`.
- MSBuild runs no command, and so not this one, where `TMPDIR` has a space or another character
  of a shell's in it.
- Two builds started together both generate. The SDK's own targets may fail when two builds of
  one framework of one project are, with this step and without.
