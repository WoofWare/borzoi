# The manifest of a project's generated files

A project says which files are generated, and how, in a manifest beside it. That of
`Foo.fsproj` is `Foo.fsproj.doggerel.toml`. It is [TOML](https://toml.io), and what it means
needs no evaluation of the project. `docs/source-generation-manifest-plan.md` is the design,
and says why it is so. What a project sees of source generation is called Doggerel.

**This format is not promised yet.** Generators are different: a generator that was built for one
release of Doggerel [also works with later ones](generator-protocol.md#what-stays-the-same).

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
| `directory` | The directory that every generated file is in, such as `Generated` or `obj/Generated`. It holds nothing else |
| `symbols` | Optional. For each conditional compilation symbol, whether it is defined |
| `output` | Any number of generated files |

`COMPILED` is defined in every file that F# compiles, and is not given in `symbols`. If a generator
asks for the syntax tree of an input that asks about any other symbol that is not given, that is
an error.

Of each `output`:

| Key | What it is |
| --- | --- |
| `file` | What it is called, in `directory`. No two outputs are one file |
| `generator` | The WebAssembly module that makes it (`docs/generator-protocol.md`). This is either the path of the module, or `{ package = "…" }` to use the generator from a NuGet package (see [below](#a-generator-from-a-package)) |
| `inputs` | Optional. Each file that the generator may ask for, by the name that the generator has for it. It doesn't have to be F# (see [below](#an-input-that-is-not-f)) |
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

`directory` is one or more names, separated by `/`. The first is that of a directory beside the
manifest, and each of the others is in the one before it. `file` is a single name: **every generated
file is directly in `directory`, and never in a directory within it.**

A name is made of ASCII letters and digits, `_`, `-` and `.`, does not start with `-` or `.`, and is
of at most 255 bytes. So `directory` can't lead out of the directory that the manifest is in. All of
`directory` is at most 1024 bytes. A `file` ends in `.fs`. The names of two outputs differ by more
than the case of a letter, since some systems take those to be one.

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
- **The package must be installed in one of NuGet's package folders.** This can be the main folder,
  which is `~/.nuget/packages` by default. It can also be a fallback folder, such as one that the
  environment variable `NUGET_FALLBACK_PACKAGES` lists (see [below](#fallback-folders)). Doggerel
  doesn't support the MSBuild property `RestoreLegacyPackagesDirectory`.

If Doggerel finds that one of these isn't the case, it reports an error. However, it can't tell
whether `project.assets.json` is out of date, and if it is, Doggerel uses the versions in it. This
can happen if:

- the project, or the list of fallback folders, has changed since the project was last restored
- a restore failed without updating the file
- the project's `obj` directory has moved, but the old one is still there
- the `obj` directory was copied from another project with the same file name

Doggerel also trusts the contents of NuGet's package folders. If you replace an installed package
with a different one that has the same name and version, Doggerel uses the replacement.

A package's name can contain ASCII letters, digits and `_`, with a single `.` or `-` between
words, and can be at most 100 bytes long. As in NuGet, the case of the letters doesn't matter.

### Fallback folders

`project.assets.json` lists the main package folder and the fallback folders that the restore used,
and Doggerel looks for the package in all of them.

**It's fine if several folders have the package, as long as the generator in each of them is the
same.** If two generators differ, that's an error. The .NET SDK uses the first folder that has the
package, but it can also remember which folder it used in the last build. So Doggerel can't know which
copy the SDK uses, and it only succeeds if that makes no difference.

**If you delete a package from one of the folders, also delete the project's `obj` directory**, then
run `dotnet restore`. Otherwise the SDK may keep looking for the copy that you deleted, and the build
fails.

These are errors too, and each error names the path where the problem is:

- **A fallback folder doesn't exist.** This is an error even if the package is in another folder,
  because the SDK needs all of them. The main folder doesn't have to exist.
- **A folder has part of the package.** For example, a restore may have been interrupted. NuGet would
  sometimes use the next folder, but Doggerel doesn't.
- **Doggerel can't tell whether a folder has the package**, for example because there is a broken link
  or a file where a directory should be, or because it isn't allowed to open a directory.
- **The output directory is where a folder or the package would be.** When Doggerel creates its
  output directory, that mustn't change which folders have the package.

## An input that is not F#

An input can be any file. For example, a generator might make an HTTP client from a JSON file that
describes the server:

```toml
[[output]]
file = "Client.fs"
generator = "generators/client.wasm"

[output.inputs]
schema = "api.json"
```

It's up to the generator what it does with an input. It can ask for the contents of any file, which
it is given exactly as they are on disk. It can also ask for the syntax tree of an F# file, which is
one whose name ends in `.fs` or `.fsi`. If a generator asks for the syntax tree of `api.json`,
Doggerel reports an error that names the file. The entries in `symbols` only affect syntax trees.

If a generator asks for a file that is longer than 64 MiB, Doggerel reports an error that names it.
Everything that a generator asks for also has to fit in its memory together, which is limited to
256 MiB (`docs/generator-protocol.md` has the details).

`api.json` doesn't have to be an item in the project. If the project [uses the MSBuild
step](#in-a-build), then changing `api.json` is enough for the next build to generate `Client.fs` again.

## An output made from another

An input whose path starts with that of `directory` is another output, and is named as the
outputs are, with `directory` before it: `Generated/Client.fs`. One that is no output is
refused, and so is a generator whose path starts so. The input's contents are what is
generated for it, and not what is on disk, whether the generator asks for its syntax tree or its
bytes.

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
- **`directory` is a directory, and no link to one**, and is spelt on disk as in the manifest.
  Another spelling, which macOS takes for it and Linux does not, is an error. If `directory` has
  several parts, such as `obj/Generated`, then this is true of each of them. The directory that holds
  the manifest, and each part of `directory`, has to be one that can be listed, to see that.
- **Doggerel makes the last part of `directory` if it doesn't exist. The parts before it must already
  exist**, and it's an error if one doesn't, with `--check` and without. For `obj/Generated`, run
  `dotnet restore` first, which makes `obj`. `dotnet build` does this for you.
- **Only the last part of `directory` belongs to Doggerel.** If `directory` is `obj/Generated`, then
  `obj` can hold anything else as well, and Doggerel ignores it.
- **A directory is one manifest's.** Two that name one directory each find the other's
  outputs there, or write over them. And if one manifest's `directory` is inside another's, then the
  other finds a directory there that it doesn't expect, which is an error.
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
  own owner. Two manifests can share the first parts of `directory`, as `obj/A` and `obj/B` do, and
  be run at once.
- **During a run, other programs may make, change and remove their own files in the directories that
  lead to `directory`.** Nothing but Doggerel may make, move, remove or replace `directory` itself, or
  change what is in it. Nothing at all may move, remove, replace or change the permissions of a
  directory that leads to it. Doggerel doesn't detect this. If it happens, a run may write somewhere
  else, or succeed when a check would fail.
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

### Generating into `obj`

If you don't want to commit the generated files, you can put them in the project's `obj` directory,
which most repositories already ignore:

```toml
directory = "obj/Generated"
```

```xml
<Compile Include="obj/Generated/Record.fs" />
```

This works with one target framework or several. All of the frameworks share one copy of each file.

**Choose `obj` if every build runs Doggerel**, and you think of the generated files as part of the
build's output. **Choose a directory outside `obj`, and commit it**, if any of these matter to you:

- You want to read the generated files on a site like GitHub, or see how they change in a pull request.
- You want people to be able to build the project without running Doggerel.
- You use `borzoi`'s language server, and want it to understand the project as soon as it has been
  cloned. The language server doesn't run Doggerel, so it can't see the files in `obj` until you
  build the project.

Some things to know about generating into `obj`:

- **Don't run `doggerel --check` or `-t:DoggerelCheck` on a clean checkout.** If the files aren't
  committed, they're all missing, so the check always fails. CI doesn't need the check in this case,
  because the build generates the files and then compiles them.
- **Write the path out in full, as `obj/Generated`**, both in the manifest and in the project. The
  directory isn't specific to a configuration or a target framework, so don't use
  `$(IntermediateOutputPath)`.
- **`obj` has to exist before `doggerel` runs.** `dotnet build` and `dotnet restore` create it. If you
  run `doggerel` by hand on a clean checkout, run `dotnet restore` first.
- **If the project moves `obj`, use a different directory.** A project can do this by setting
  `BaseIntermediateOutputPath` or by using the artifacts output layout. Doggerel doesn't read any of
  the project's properties, so `obj/Generated` always means a directory next to the manifest. Nothing
  creates `obj` there in such a project, so it's an error. A single name, such as `Generated`, always
  works.
- **`dotnet clean` doesn't delete the generated files.** You don't need it to, because every build
  updates any that are out of date. If you do want to start again, you can delete `obj/Generated`, or
  all of `obj`.
- **You have to delete the old file when you rename or remove an output**, as in any other directory:
  until you do, the build fails with an error that names the file. If the files aren't committed, this
  can also happen when you switch to a branch that has different outputs, because Git doesn't delete
  files that it ignores.

You can use other nested directories too, such as `Generated/Json`, but Doggerel only creates `Json`.
`Generated` has to exist already. Git doesn't keep empty directories, so if you don't commit anything
in `Generated`, a clean checkout doesn't have it, and the build fails.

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
