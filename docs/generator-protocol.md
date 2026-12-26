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

**Nothing here is promised yet.** Each message starts with the digest of the format
it is written to, and a reader refuses any other. So a change to the format is a new
schema, not a migration. Promising the format to anyone outside this repository
waits until the tree a generator gives has stopped moving (WoofWare/borzoi#1742).

## A run

The host calls `step` with no answers. While the result is `need`, it answers each
request and calls `step` again with every answer so far, those already given
included. `done` and `refuse` end the run.

- **`step` depends on its input alone.** It keeps nothing between calls, and given the
  same input again it gives the same result. So a generator reads straight down: it
  runs from the top each time, and where an answer is missing it gives `need`.
- **The order of `answers` means nothing.** A host may list them in any.
- **An answer is always one.** What the host cannot answer ends the run, and `step` is
  not called to hear of it: a file that the project does not declare for this output,
  one that does not parse, or one longer than 64 MiB.
- **A run ends.** A `need` of nothing but what has been answered is refused, and so is
  one after the 1024th call. A generator that needs many files asks for them together.

## Values

A message is one `Input` or one `Output`, and ends where it ends. A value is written
as its parts in order, with nothing between or around them:

| type | bytes |
| --- | --- |
| `digest` | 8 bytes, the lowest first |
| `uint` | an unsigned number of at most 64 bits: seven bits a byte, the lowest first, with the top bit set on every byte but the last (LEB128), in the fewest bytes that hold it |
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
Input = schema:digest parameters:bytes answers:[Answered]

Answered = request:Request answer:bytes

Output = schema:digest result:Result

Result =
  | need requests:[Request 1]
  | done file:bytes
  | refuse why:string

Request =
  | syntax-tree path:string language:Language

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

No two of an `Input`'s `answers` are of one request.

## What the parts mean

- `parameters` are the generator's own. The host passes them on and does not read them.
- `done`'s `file` is the file generated, as a tree: a `File` of
  [`print-wire.md`](print-wire.md).
- `refuse` is the generator's own refusal, and `why` is for a person to read.
- `syntax-tree` asks for the syntax tree of a declared F# file, read as F# of
  `language`. `path` is the file's as the project declares it, to the letter: `a.fs`
  and `./a.fs` are two paths. The answer is a `File` of
  [`syntax-wire.md`](syntax-wire.md), of the facade of `language`. Which facade that
  is the wire says, by its digest; which language it is of only the request does,
  since a facade may be several's.

## Why variants have names

Requests and results are what grows. A host that is given a kind of request it does
not know refuses it, and with a name in the message it can say which: the
generator's author reads `file-bytes`, and not that there is no request 1. It is also
what will let a kind be added, once the format is promised, with no change for a
generator that does not ask for it.

## The schema's digest

`schema` is the 64-bit FNV-1a hash of the words of the table of values above, its
header left out, and then of the grammar's, its comments left out; each word is
followed by a space.
