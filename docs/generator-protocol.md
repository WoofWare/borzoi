# What a source generator and its host say to each other

A source generator is one pure function from bytes to bytes, `step`
(WoofWare/borzoi#1744). It opens no file and calls nothing: it says what it needs,
and the host calls it again with the answers.

```
step(parameters, answers so far)  ->  need requests  |  done file  |  refuse why
```

This is the format of what `step` is given, an `Input`, and of what it gives back,
an `Output`. `crates/generator` writes and reads both, and the tests build an
encoder and a decoder from the grammar below and hold the crate to them.

**A generator doesn't have to be built again when you upgrade Doggerel.** The protocol has a
version, which is now 1. A newer Doggerel still runs the generators that were built for an older
version. "[What stays the same](#what-stays-the-same)" says exactly what a generator can rely on.

## Where to start

To write a generator, read these documents in this order:

1. This one says how a generator is run, and how to make one as a WebAssembly module.
2. [`syntax-wire.md`](syntax-wire.md) says how to read an F# file that is an input. You don't
   need it if none of your inputs is F#: a generator can ask for the bytes of any file, and
   parse them itself.
3. [`print-wire.md`](print-wire.md) says how to write the file that is generated.
4. [`generator-manifest.md`](generator-manifest.md) says how a project runs a generator.

You can use any language that compiles to WebAssembly. In Rust, the crates of this repository
can read and write the bytes for you: `crates/generator/remove-options` is a generator that
uses them.

## A run

The host calls `step` with no answers. While the result is `need`, it answers each
request and calls `step` again with every answer so far, those already given
included. `done` and `refuse` end the run.

- **`step` depends on its input alone.** It keeps nothing between calls, and given the
  same input again it gives the same result. So a generator reads straight down: it
  runs from the top each time, and where an answer is missing it gives `need`.
- **The order of `answers` means nothing.** A host may list them in any.
- **An answer is always one.** What the host cannot answer ends the run, and `step` is
  not called to hear of it. For any request, that is a file that the project does not declare
  for this output, or one that is longer than 64 MiB. For a syntax tree, it is also a file that is
  not F#, one that is not UTF-8, one with a line longer than 4,194,303 bytes, one that does not
  parse, one whose conditions ask about a symbol that the project gives no value, or one with a
  [directive that the host can't read](#directives-that-the-host-cant-read).
- **A run ends.** A `need` of nothing but what has been answered is refused, and so is
  one after the 1024th call. A generator that needs many files asks for them together.

## Values

A message is one `Input` or one `Output`, and ends where it ends. A value is written
as its parts in order, with nothing between or around them:

| type | bytes |
| --- | --- |
| `uint` | an unsigned number of at most 64 bits: seven bits a byte, the lowest first, with the top bit set on every byte but the last (LEB128), in the fewest bytes that hold it |
| `int` | a signed 64-bit number `n`, as the `uint` `2n` if it is not negative and `-2n - 1` if it is |
| `bytes` | how many there are, a `uint`, then those bytes |
| `string` | a `bytes` that is UTF-8 |
| `[T]` | the number of its elements, a `uint`, then each `T` |
| `[T 1]` | a `[T]` of at least one element |
| a record | each of its fields, in order |
| a union | the variant's name, a `string`, then each of the variant's fields, in order |

## The grammar

The grammar gives a record as `Name = field:type …` and a union as `Name =` and a
line for each variant. What follows `--` is a comment.

```generator-protocol
Input = version:uint parameters:[Entry] answers:[Answered]

Entry = key:string value:Value

Value =
  | text text:string
  | integer integer:int
  | true
  | false
  | list items:[Value]
  | table entries:[Entry]

Answered = request:Request answer:bytes

Output = version:uint result:Result

Result =
  | need requests:[Request 1]
  | done file:bytes
  | refuse why:string

Request =
  | syntax-tree input:string language:Language
  | file-bytes input:string

Language =
  | 4.6
  | 4.7
  | 5.0
  | 6.0
  | 7.0
  | 8.0
  | 9.0
  | 10.0
  | 11.0
```

`version` is the version of the protocol, 1.

No two of an `Input`'s `answers` are of one request.

Each table has only one encoding. Its entries are sorted by key, comparing the keys byte by byte,
and no two entries have the same key. This also applies to `parameters`. A value can be inside at
most 64 lists and tables, not counting `parameters` itself.

## Examples

These are the bytes of an `Input` with one parameter, `prefix = "My"`, and no answers:

```hex input
01                          -- version: 1
01                          -- parameters: one entry
06 70 72 65 66 69 78        --   its key, "prefix"
04 74 65 78 74              --   its value's variant, "text"
02 4d 79                    --   the text, "My"
00                          -- answers: none
```

These are the bytes of an `Output` that asks for the input `source`, read as F# 10.0:

```hex output
01                                       -- version: 1
04 6e 65 65 64                           -- the result's variant, "need"
01                                       -- requests: one
0b 73 79 6e 74 61 78 2d 74 72 65 65      --   its variant, "syntax-tree"
06 73 6f 75 72 63 65                     --   input, "source"
04 31 30 2e 30                           --   language, "10.0"
```

These are the bytes of an `Input` with no parameters, and one answer. The generator asked for the
bytes of the input `schema`, and the file contains `{}`:

```hex answered
01                               -- version: 1
00                               -- parameters: none
01                               -- answers: one
0a 66 69 6c 65 2d 62 79 74 65 73 --   its request's variant, "file-bytes"
06 73 63 68 65 6d 61             --   input, "schema"
02 7b 7d                         --   the answer, "{}"
```

## What the parts mean

- `parameters` is a table of settings for the generator, which the project chooses. The host passes
  it on without checking it, so a generator should `refuse` if there is a key that it doesn't
  recognise. Otherwise, nobody would notice a misspelt key.
- `done`'s `file` is the file generated, as a tree: a `File` of
  [`print-wire.md`](print-wire.md).
- `refuse` is the generator's own refusal, and `why` is for a person to read. Keep `why` to
  one line, as a build's error shows only the first. A generator can't point at a place in the
  source, because a syntax tree doesn't say where its nodes were. Name the declaration that
  is wrong instead.
- `syntax-tree` asks for the syntax tree of a declared F# file, read as F# of
  `language`. `input` is the generator's own name for the file, such as `source`, and
  is compared to the letter. Which file has that name is the project's to say, and a
  generator does not see its path. The answer is a `File` of
  [`syntax-wire.md`](syntax-wire.md), of the facade of `language`. Which facade that
  is the wire says, by its digest; which language it is of only the request does,
  since a facade may be several's.

  The tree has the doc comments of the file's declarations
  ([`syntax-wire.md`](syntax-wire.md#doc-comments)), and no other comments.

  If a file has neither a namespace nor a module declaration at its top, F# names its module
  after the file. A generator doesn't know that name, so it can't refer to what the file defines.

  If a file uses syntax that F# of `language` doesn't have, then today that is an error, and it ends the
  run. A later Doggerel may instead read the file as the newer version of F# that the project uses, and
  put an [`Unsupported`](syntax-wire.md#syntax-that-the-version-doesnt-have) in place of each piece of
  syntax that `language` doesn't have. So handle `Unsupported` now: refuse if it stands for
  something that you need.

  A file is F# if its path in the project's manifest ends in `.fs` or `.fsi`, in upper or lower
  case. Asking for the syntax tree of any other file ends the run.
- `file-bytes` asks for the contents of a declared file, such as a JSON file. `input` is a name of
  the generator's own, as for `syntax-tree`. The answer is exactly the bytes of the file. The host
  doesn't decode them, so a text file can start with a byte-order mark, have Windows line endings,
  or not be UTF-8. The project's conditional compilation symbols make no difference. An empty file
  is answered with no bytes.

  The file can be of any kind, including F#. A generator can ask for both the bytes and the syntax
  tree of the same input. If the input is itself a generated file, its bytes are the text that was
  just generated for it.

  All the answers of a run are in the module's memory together, so a generator that asks for several
  large files can go over the limit [below](#a-generator-as-a-webassembly-module), even though each
  is shorter than 64 MiB. The Rust library in this repository copies each answer once, so it needs
  twice the size of all the answers.

### Directives that the host can't read

The host refuses to give the syntax tree of a file that has one of these directives, and the error says
which line it is on:

- `#light` or `#indent`. But `#light`, `#light "on"` and `#indent "on"` are fine on a line of their own. Only
  spaces can be before one there, a line break has to be after a `#light` with no argument, and a `//`
  comment can only be after the `"on"`;
- `#line 5`, or `# 5`, which means the same, if there is a comment after it on its line, if the file ends
  without a line break after it, or if the number has a digit that isn't one of `0` to `9`. Otherwise it is
  fine, as in `#line 5 "Lexer.fsl"`, and other code can be before it on its line.

The compiler's lexer skips some of these, and the host's doesn't yet, so the host's tree could be wrong. One
in a string, a comment or a branch that conditional compilation leaves out doesn't count.

The check is broad on purpose: the host only looks at what follows the `#`. So it can refuse a valid file
that has no directive, if the name of a flexible type looks like one. Here `#line` does, and so would
`#ⅠStore`, which starts with a Roman numeral:

```fsharp
type line = interface end
let f (x : #line) = x
```

A later version may answer where this one refuses. The host gives the bytes of a file whatever directives it
has.

## A generator as a WebAssembly module

A generator may be a WebAssembly module, a binary one of the core specification. It
imports nothing, since all that a generator has is in its input, and it exports four
things:

| export | type | what it is |
| --- | --- | --- |
| `doggerel_protocol_1` | anything, such as a function `() -> ()` | says that the generator uses version 1 of the protocol. The host only looks at the name |
| `memory` | a memory | where the host puts the input, and finds the output |
| `allocate` | `(i32) -> (i32)` | given a length in bytes, where in `memory` the host may write that many |
| `step` | `(i32, i32) -> (i64)` | given where the input is and its length, where the output is, in the high 32 bits, and its length, in the low |

For each call of `step` the host makes a new instance of the module, calls `allocate` once
with the input's length, writes the `Input` there, and calls `step` with that place and
that length. It copies the `Output` out of `memory` and drops the instance. So a module
frees nothing, and what it keeps in its memory or its globals is gone at the next call.
Every number is unsigned. Any other export is ignored, but for one that names another version of
the protocol: a module has to name exactly one.

A module that is not like this is refused before it is run. A call is refused if

- it takes more than 256 MiB of memory, counting 16 bytes for each element of a table;
- it is not finished after 10000000000 units of fuel, about one for each instruction;
- it traps. A stack that is too deep is a trap: calls may be 65536 deep, and have 16 MiB of
  locals between them. A generator that has a reason to give says it with `refuse`;
- what `allocate` or `step` gives is not in `memory`.

None of these depends on the machine, and neither does anything a module computes: a NaN
that an operation makes is always the canonical one, with its sign bit clear.

The host has WebAssembly 2.0 but for its vectors, and of 3.0 it has several memories, tail
calls and extended constant expressions.

## Why variants have names

Requests and results are what grows. A host that is given a kind of request it does
not know refuses it, and with a name in the message it can say which: the
generator's author reads `type-of`, and not that there is no request 1. It is also
what lets a new version of the protocol add a kind with no change for a generator that
does not ask for it.

## Versions

One number, the version of the protocol, covers everything that a generator and its host say to each
other: the messages in this document, the syntax trees of [`syntax-wire.md`](syntax-wire.md), and the
generated files of [`print-wire.md`](print-wire.md). A change to any of the three is a new version.

A module says which version it uses by the name of an export, so that the host knows before it
calls the module. Each message starts with the version too. If a module uses an older version than
the host's, the host translates every message, and the module sees only its own version. If it uses a
newer one, the host refuses it, and says to upgrade Doggerel.

Version 1 is the only version. The generators for Doggerel 0.1 used an earlier format that had no
version, and Doggerel no longer runs them.

## What stays the same

Suppose that a generator was built for a released version of Doggerel. With any later release:

- **It still runs**, without being built again, and has the same limits or higher ones: the number
  of calls, the size of a file, and a call's memory, fuel and stack.
- **It can ask for the same things**, including the syntax tree of a file in each version of F# that it
  could ask for before. The answers have the format that they had.
- **It is told if it can't see part of a file.** If a file has syntax that an older version of F# or of
  the protocol can't express, then Doggerel puts an
  [`Unsupported`](syntax-wire.md#syntax-that-the-version-doesnt-have) there, or ends the run with an
  error. It never leaves the syntax out without saying so.
- **A file that it gives is still accepted.** The [rules for what a file can
  contain](print-wire.md#what-a-reader-refuses) can become more permissive, but they don't become
  stricter. There is one exception. If a rule allowed a file that never worked, because Doggerel
  printed F# that the compiler rejects or reads as something else, then a later release can refuse it.

This is not promised:

- **The exact text of a generated file.** A later release can print the same file differently, such as
  with fewer parentheses. If you commit your generated files, you may have to generate them again
  after you upgrade.
- **The syntax tree of a file that Doggerel read wrongly.** If it gives a different tree from the F#
  compiler's, a later release can correct that.
- **What a file for `Preview` can contain.** That follows the preview version of F#.
- **That a file with newer syntax is an error.** Today it ends the run, and a later release can give the
  file with an `Unsupported` in it. In the same way, a later release can give a file with a [directive that
  the host can't read](#directives-that-the-host-cant-read) today.
- **The words of an error**, and those of an `Unsupported`'s `what`.

A generator that is built for a newer version isn't promised to run on an older Doggerel. Nor is
any of this promised for a version of Doggerel that hasn't been released.
