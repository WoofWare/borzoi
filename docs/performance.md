# Where Borzoi spends its time

This snapshot compares `d6566c2d4` with the combined changes to
[directive recognition](https://github.com/WoofWare/borzoi/pull/2318),
[lex-filter dispatch](https://github.com/WoofWare/borzoi/pull/2319),
[filtered token storage](https://github.com/WoofWare/borzoi/pull/2320),
[tree construction](https://github.com/WoofWare/borzoi/pull/2321),
[inference](https://github.com/WoofWare/borzoi/pull/2322) and
[resolution](https://github.com/WoofWare/borzoi/pull/2323).
It uses release builds on an M5 Max, rustc 1.99.1 and
`dotnet/fsharp` at `142fe4e6a` from the dev shell. The machine was busy, so
the comparisons use retired instructions and bytes requested from the
allocator. The wall times varied too much to estimate a gain in ns/byte.

## Parsing and analysing a file

The 290 UTF-8 `.fs` files under `src` total 12,682,806 bytes. Each row is the
minimum of three runs, in instructions per source byte. The parse row includes
the first three rows. Resolution and inference each measure their own work,
given the preceding phase's output. Each file is analysed in isolation against
FSharp.Core, System.Runtime and netstandard.

| Phase | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| Lexing and preprocessing | 111.2 | 89.3 | 19.7% |
| Lexical diagnostics | 11.9 | 11.9 | 0% |
| Lex-filter | 211.7 | 189.2 | 10.6% |
| **Whole parse** | **572.8** | **527.8** | **7.9%** |
| Name resolution | 929.0 | 921.6 | 0.8% |
| Inference | 185.8 | 154.4 | 16.9% |

The lexer checks for a hash before scanning the rest of a directive line
or classifying the preceding identifier. A lex-filter rule that passes a
token on leaves it with the caller. The filter and tree builder size their
buffers from the input. Together these cut allocation requests during a
parse from 53.20 to 34.31 bytes per source byte, counting the full new size
on every reallocation. The syntax tables retained after parsing went from
13.7 to 13.2 bytes per source byte. Over all 5,599 UTF-8 `.fs` files,
including the tests, the parse went from 736.6 to 680.2 instructions and
66.64 to 40.90 requested bytes per source byte.

Peak memory is a separate measurement. Two passes of `parse_bench` over all
6,761 UTF-8 `.fs`, `.fsi` and `.fsx` files (45,254,356 bytes) took 15.4 billion
cycles before and 13.8 billion after. Peak process footprint fell from
659–663 MiB to 449–450 MiB. These are whole-process counters including input
loading. Each build ran twice, reversing the order for the second pair.
The largest file, `ComparersRegression.fs`, alone has over three million
raw tokens. The peak depends heavily on what files are in the run.

Inference filters by syntax kind before constructing reference-counted node
handles, gathers module facts in one traversal and skips the ancestor walk
for rejected uses when no module can reject a use. Resolution still costs
more than parsing and inference together on this workload. Its pre-scan of
declarations is worth profiling further for the LSP. Doggerel needs neither
resolution nor inference.

As a check on behaviour, the two builds produced identical per-file hashes
of token kinds and ranges, tree structure and ranges, and diagnostics for
all 6,761 files at both F# 5 and F# 11 with `COMPILED` defined. That check
compares the two builds. The corpus tests against FCS separately check
resolution and inference on their usual samples.

### Repeating the measurements

Run in `nix develop`. The instruction counters require macOS. Link the
semantic benchmark against the release libraries directly because the
crate's dev-dependencies also run a reference walk during resolution.

```sh
cargo run --release -p borzoi-sema --example parse_counts
PARSE_COUNTS_SUBDIR=. cargo run --release -p borzoi-sema --example parse_counts

cargo build --release -p borzoi-sema -p borzoi-assembly -p borzoi-cst
rustc --edition=2024 -O -L dependency=target/release/deps \
  --extern borzoi_cst=target/release/libborzoi_cst.rlib \
  --extern borzoi_assembly=target/release/libborzoi_assembly.rlib \
  --extern borzoi_sema=target/release/libborzoi_sema.rlib \
  crates/sema/examples/sema_counts.rs -o target/sema_counts
SEMA_COUNTS_FSHARP_CORE="$DOTNET_ROOT/sdk/10.0.401/FSharp/FSharp.Core.dll" target/sema_counts
```

For the whole-process run, build [parse_bench](../crates/cst/examples/parse_bench.rs)
as described there, then run

```sh
find "$BORZOI_CORPUS" -type f \( -name '*.fs' -o -name '*.fsi' -o -name '*.fsx' \) \
  | LC_ALL=C sort > target/paths.txt
/usr/bin/time -l target/parse_bench 2 < target/paths.txt
```

## Doggerel

For a small input, the largest cost is loading the generator. In a single
command Doggerel already [loads each generator path once](../crates/generator/command/src/generate.rs).
Keeping outputs together in one manifest pays off. The interpreter
[translates eagerly](../crates/generator/src/module.rs) so that a call's fuel
budget is independent of previous calls.

The table gives millions of instructions for a fresh `doggerel --check`
process, median of five runs. The one-record input is Myriad's 297-byte
`ConsumePlugin/RecordFile.fs`. The larger inputs repeat it with distinct
record names. Each output uses the same input and `remove-options` module.
The final column is the difference between the two runs divided by seven.

| Records per input | One output | Eight outputs | Per extra output |
| ---: | ---: | ---: | ---: |
| 1 | 118.7 | 139.6 | 3.0 |
| 32 | 162.3 | 483.1 | 45.8 |
| 128 | 294.6 | 1,536.5 | 177.4 |

In an in-process measurement, loading the 512,193-byte module cost 92.5
million instructions. Running the loaded module through `borzoi_generator::run`
cost 2.4 million for one record and 171.6 million for 128. The latter includes
parsing (20.9 million) and writing the syntax tree to the wire (15.5 million),
measured separately on the same text. The same run with the native generator
cost 68.8 million. Both produced identical text. Final printing cost another
5.1 million. These are medians of seven batches and exclude file I/O.

For the command measurement, build in `nix develop`, then use the
[manifest example](generator-manifest.md) with the module below and the
Myriad file from `$BORZOI_MYRIAD_CORPUS`. Generate the files once before
measuring `/usr/bin/time -l target/release/doggerel --check MANIFEST`.

```sh
cargo build --release -p borzoi-generate
cargo rustc --release --locked -p borzoi-remove-options --lib \
  --crate-type cdylib --target wasm32-unknown-unknown
# target/wasm32-unknown-unknown/release/borzoi_remove_options.wasm
```

## Project evaluation and the LSP

On the restored `WoofWare.Incremental` project (82 Compile items, 314,098
source bytes), the baseline server spent 362 million instructions evaluating
the project and 2.55 million revalidating a current evaluation. A separate
`borzoi-msbuild` evaluation read 201 distinct files totalling 1.50 MB. Reusing
parsed imports reduced that evaluation from 408 to 354 million instructions.

The first semantic tokens request for `Stack.fs` took 3.84 billion
instructions with an empty on-disk assembly cache and 1.12 billion in a
new process with the populated cache. Repeating the experiment on the
changed build gave 3.73 and 1.04 billion respectively. This measures the
entire request, including reading project sources and building the
environment. Set `BORZOI_LSP_CACHE_DIR` to keep the cache across starts.

Once the project was open, each comment edit plus diagnostics, semantic
tokens and hover parsed one file, reused one parse and opened no source
files. The server still made 240 source file checks across those requests.
In one five-edit run on the baseline, instruction counts ranged from 46
to 201 million. The number of `stat` calls validating the evaluation
ranged from 435 to 1,830. The changed build took about 42 million
instructions with 435 such calls. Compare the validation columns in
`edit_counts` before attributing a difference to the parser.

The examples use that project by default from the whole-project corpus cache.
Run in `nix develop` with a restored project available.

```sh
EVAL_COUNTS_MSBUILD=0 cargo run --release -p borzoi --example eval_counts
export EDIT_COUNTS_ASSEMBLY_CACHE="$(mktemp -d)"
cargo run --release -p borzoi --example edit_counts
target/release/examples/edit_counts
```
