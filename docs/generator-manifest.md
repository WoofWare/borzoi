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
| `directory` | The directory, beside the manifest, that every generated file is in. It holds nothing else |
| `symbols` | Optional. For each conditional compilation symbol, whether it is defined |
| `output` | Any number of generated files |

`COMPILED` is defined in every file that F# compiles, and is not given in `symbols`. An input
that asks about any other symbol that is not given is refused when it is read.

Of each `output`:

| Key | What it is |
| --- | --- |
| `file` | What it is called, in `directory`. No two outputs are one file |
| `generator` | The WebAssembly module that makes it (`docs/generator-protocol.md`) |
| `inputs` | Optional. Each file that the generator may ask for, by the name that the generator has for it |
| `parameters` | Optional. Text that the generator is given as it is. It is empty if it is not here |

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
