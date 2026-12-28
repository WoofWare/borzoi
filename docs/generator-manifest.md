# The manifest of a project's generated files

A project says which files are generated, and how, in a manifest beside it. That of
`Foo.fsproj` is `Foo.fsproj.borzoi.toml`. It is [TOML](https://toml.io), and what it means
needs no evaluation of the project. `docs/source-generation-manifest-plan.md` is the design,
and says why it is so.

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
| `directory` | Where every generated file is. It holds nothing else, but for files and directories whose names start with `.` |
| `symbols` | Optional. For each conditional compilation symbol, whether it is defined |
| `output` | Any number of generated files |

`COMPILED` is defined in every file that F# compiles, and is not given in `symbols`. An input
that asks about any other symbol that is not given is refused when it is read.

Of each `output`:

| Key | What it is |
| --- | --- |
| `file` | Where it is in `directory`. No two outputs are one file |
| `generator` | The WebAssembly module that makes it (`docs/generator-protocol.md`) |
| `inputs` | Optional. Each file that the generator may ask for, by the name that the generator has for it |
| `parameters` | Optional. Text that the generator is given as it is. It is empty if it is not here |

## Paths

A path is relative to the manifest, but for `file`, which is relative to `directory`. Its
parts are separated by `/`, and none is empty or `.`. One longer than 1024 bytes is
refused, and a system may not open one that is shorter. The systems this is for are Linux and
macOS.

- `generator` and `inputs` may start with `..`, any number of times, and hold `..` nowhere
  else. They hold no `\` and no control character.
- `directory` and `file` lead nowhere outside. A part of one is made of ASCII letters and
  digits, `_`, `-` and `.`, and does not start with `-` or `.`. The last part of a `file`
  ends in `.fs`, and no other part does.
- Two outputs, and the directories they are in, differ by more than the case of a letter,
  since some systems take those to be one.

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

`borzoi-generate MANIFEST` generates every output of the manifest, and writes those that are
not on disk as they are to be. `borzoi-generate --check MANIFEST` writes nothing, and fails
naming each output that is missing or differs.

- **Everything is generated before anything is written.** If an output cannot be, none is
  written, and every reason that is known is told: an input or a generator that cannot be
  read is told before any is run. If one cannot be written, those before it are, and are
  said, and running again writes the rest. A name that is too long for the system is found
  only then.
- **What is in `directory` and is no output is an error**, with `--check` and without, and is
  not removed. An output that is renamed leaves its old file, which the project may still
  compile. A link is an error, and so is a directory that no output is in. A check says which
  outputs are missing or differ as well.
- **`directory` is spelt on disk as in the manifest.** Another spelling, which macOS takes for
  it and Linux does not, is an error.
- **A directory is one manifest's.** Two that name one directory each find the other's
  outputs there, or write over them.
- **What is as it is to be is not touched**, so a build after it has nothing to redo. What is
  written is written whole: another file beside it takes its name. So it has the permissions
  of a new file, and is no longer a hard link of another. A run that is killed may leave that
  file, whose name starts with `.borzoi-`, and it may be deleted. A loss of power soon
  after a run may undo some of what it wrote, which a check then says.
- **An output is UTF-8** with no byte-order mark, and its lines end in a line feed. A
  repository that commits outputs, and has Git change the ends of lines, says `eol=lf` of
  `directory` in `.gitattributes`.
- An input or a generator that leads into `directory` is refused, however its path is spelt.

It ends with 0 if all is done, 1 if anything is an error, and 2 if it is not told what to do.
What it writes is said on standard output, and errors on standard error.
