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
| `generator` | The WebAssembly module that makes it (`docs/generator-protocol.md`). This is either the path of the module, or `{ package = "…" }` to use the generator from a NuGet package (see [below](#a-generator-from-a-package)) |
| `inputs` | Optional. Each file that the generator may ask for, by the name that the generator has for it |
| `parameters` | Optional. A table of settings for the generator (see [below](#parameters)). It is empty by default |

### Parameters

The settings that a generator understands are up to the generator. For example, one might let you
choose which types to generate code for:

```toml
[output.parameters]
types = ["InnerType", "JsonRecordType"]
```

A value can be a string, a boolean, an integer that fits in 64 bits, a list or a table, with at
most 64 lists and tables inside each other. The order of the keys in a table makes no difference.

Doggerel reports an error for floating-point numbers, dates and times. If a generator needs one of
those, it can take it as a string. Doggerel doesn't check the parameters in any other way: if you
misspell a key, it's the generator that has to report the error.

## Paths

`inputs` are paths, relative to the manifest, and so is `generator` unless it names a package. The
parts of one are separated by `/`, and none is empty or `.`. It may start with `..`, any number of
times, and holds `..` nowhere else. It holds no `\` and no control character. One longer than 1024
bytes is refused, and a system may not open one that is shorter. The systems this is for are Linux
and macOS.

`directory` and `file` are names, and not paths: **every generated file is in one directory
beside the manifest, and in none within it.** A name is made of ASCII letters and digits, `_`,
`-` and `.`, does not start with `-` or `.`, and is of at most 255 bytes. A `file` ends in
`.fs`. The names of two outputs differ by more than the case of a letter, since some systems
take those to be one.

## A generator from a package

A generator can come from a NuGet package that the project references:

```toml
[[output]]
file = "Json.fs"
generator = { package = "Some.Plugin" }
```

The package must contain the generator at `doggerel/generator.wasm`, so a package can only
contain one generator.

The manifest doesn't say which version of the package to use. Doggerel uses the version that
`dotnet restore` chose, which it reads from `obj/project.assets.json` in the project's directory.
**Before you run `doggerel` by hand, make sure that `dotnet restore` succeeds.** `dotnet build` does
this for you.

For Doggerel to find the package:

- **The manifest must be named after the project.** The manifest of `Foo.fsproj` must be called
  `Foo.fsproj.doggerel.toml`.
- **The project must have been restored successfully**, and its `obj` directory must be next to
  the project file. Doggerel doesn't support projects that move `obj`, for example by setting
  `BaseIntermediateOutputPath` or by using the artifacts output layout.
- **The project must be the last one restored in its directory.** If two projects are in the same
  directory, restoring one overwrites the `project.assets.json` of the other.
- **The project must use the package**, either directly or because another package depends on it.
  If several of its target frameworks use the package, they must use the same version.
- **The package must be installed in NuGet's main package folder**, which is `~/.nuget/packages`
  by default. Doggerel doesn't look in fallback folders, such as those that the environment
  variable `NUGET_FALLBACK_PACKAGES` lists. It also doesn't support the MSBuild property
  `RestoreLegacyPackagesDirectory`.

If Doggerel finds that one of these isn't the case, it reports an error. However, it can't tell
whether `project.assets.json` is out of date, and if it is, Doggerel uses the versions in it. This
can happen if:

- the project has changed since it was last restored
- a restore failed without updating the file
- the project's `obj` directory has moved, but the old one is still there
- the `obj` directory was copied from another project with the same file name

Doggerel also trusts the contents of NuGet's package folder. If you replace an installed package
with a different one that has the same name and version, Doggerel uses the replacement.

A package's name can contain ASCII letters, digits and `_`, with a single `.` or `-` between
words, and can be at most 100 bytes long. As in NuGet, the case of the letters doesn't matter.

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

Every generated file must be listed in the project as a `Compile` item, like any other source
file. If you commit the generated files, that is all a build needs.

The NuGet package `WoofWare.Doggerel` (built from `crates/generator/package`) runs `doggerel` as
part of the build. If a project references the package, then `dotnet build` brings the generated
files up to date before it compiles, so you don't have to commit them. The package includes
programs for Linux (x64 and arm64) and macOS (arm64). Doggerel doesn't support Windows or 32-bit
systems.

### Settings and targets

- **`DoggerelCommand`** is the path of the `doggerel` program to run. By default, it is the
  package's program for the platform that is running the build. If the package has no program for
  that platform, the build fails until you set this property. A relative path starts from the
  project's directory. Doggerel does not search `PATH`, so `doggerel` on its own means a file of
  that name in the project's directory.
- **`DoggerelGenerateOnBuild`**: set this to `false` to stop builds from generating files.
- **`dotnet build -t:DoggerelGenerate`** generates the files without compiling the project.
- **`dotnet build -t:DoggerelCheck`** runs `doggerel --check`, which reports problems without
  changing any files. It runs once, even if the project has several target frameworks.

A project can also use the MSBuild step without the package: import
`crates/generator/command/msbuild/WoofWare.Doggerel.targets` and set `DoggerelCommand`.

### What to expect

- **A build generates the same files as running `doggerel` by hand.** The build passes
  `doggerel` the path of the manifest, and doesn't pass it any of the project's properties, items
  or conditional compilation symbols.
- **If `doggerel` reports an error, the build fails before compiling.** If the error message has
  several lines, the build error contains only the first one; the rest are in the build log. If
  the project's path contains a `:`, MSBuild may not recognise the message at all. The build still
  fails, but its error says only that `doggerel` failed, and the message itself is in the log.
- **If `doggerel` can't be run, the build fails with an error that contains its path.** This also
  applies if the file is empty. We don't detect a program that is damaged in some other way.
- **Only the user who restored the package can run its program**, because of the file permissions
  that NuGet sets. If a different user runs the build using the same packages folder, the build
  fails.
- **`doggerel` runs once for each target framework being built**, possibly at the same time. If
  every file is already up to date, it doesn't write anything, so the project isn't compiled
  again. The exception is when a file is first generated by two frameworks at the same time: the
  next build may then compile some of the frameworks again.
- **Opening the project in an editor also generates the files.** This is because editors run a
  *design-time build*, which works out the compiler's arguments without compiling. If `doggerel`
  reports an error, the editor doesn't receive those arguments until you fix the problem.

### Known problems

- MSBuild can't run any external command, including `doggerel`, if the value of `TMPDIR` contains
  a space or another character that is special to the shell.
- If you start two builds of the same project and target framework at once, the .NET SDK's own
  targets may fail. This can happen without Doggerel too. Doggerel itself supports two builds
  running at once.
