# Version 1 of the protocol that generators speak

The tests in `../version_1.rs` hold Doggerel to these files. **Once a Doggerel with version 1 has been
released, never change them**, but for the two whose names have `.generated.` in them. They stand for the generators that people have already built, which must
not stop working. "Changing a format" in `crates/generator/AGENTS.md` says what to do instead.

| File | What it is |
| --- | --- |
| `formats.txt` | The digest of each format that version 1 is made of |
| `messages.txt` | A message of each kind, in hexadecimal. Between them they have every kind of request, result and value |
| `Source.fs` | The file whose syntax tree is in the `input` message, once for each version of F# |
| `print-files.txt` | Generated files, in hexadecimal, which between them have every form of the print tree |
| `print-files.generated.txt` | What Doggerel prints for each of them |
| `remove-options.wasm` | `crates/generator/remove-options` as a module, built with the devshell's Rust from the commit that last changed this file |
| `Record.fs` | An input for that module |
| `Record.generated.fs` | What Doggerel generates from it |

Doggerel doesn't promise the exact text that it prints. So if you change the printer, you can update the
two `.generated.` files by running the tests with `BORZOI_UPDATE_MANIFESTS=1`. First check that the new
text means the same as the old.
