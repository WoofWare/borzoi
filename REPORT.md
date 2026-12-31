# #1254: share a parse between symbol sets that agree on what it read

`claude/parse-cache-by-symbols-read-1254`, one commit `9a65561` on `origin/main` `39acbb9`: "Reuse a parse under other symbols that agree on every name it read".

## The change

`ParseMemo::parse` (`crates/lsp/src/parses.rs`) answers in three ways now:
1. the parse remembered for the file under exactly these inputs, as before;
2. **new:** a parse remembered under other symbols, if the text, the kind and the language version are the same and the old and new symbols agree on every name the parse looked up (`queried_symbols`). It's copied with the new symbols (`SourceParse::under`), so `symbols()` still reports what was asked for, and counted as reused;
3. a fresh parse.

Why it's sound: the preprocessor reads the symbols only through a lookup that records the name before answering. If two symbol sets agree on every name one parse looked up, the other parse would make the same lookups, get the same answers, and build the same tree.

## Counts

- **A project with one world: nothing changes.** Path 2 only fires when the symbols change. Every count pinned in the suite (`observed_counts`, the memo's own model test) is unchanged, but one: below.
- **A second world parses only the files that read a name it changes.** New test `a_second_symbol_set_parses_only_the_files_that_read_its_names`: three files, one with `#if NET8_0_OR_GREATER`. The first symbol set parses 3. Adding `NET8_0_OR_GREATER` parses 1 and reuses 2. Over the prototype's projects that's about 10% of files per extra world.
- **The one pin that moved:** `observed_counts::a_define_change_keeps_the_env`. It said a new define re-parses every file (`parsed >= n - 2`). No file in that fixture reads the define, so now it parses none (`parsed == 0`). That's the intended change, and its doc comment says so.

## Tests

- The memo's model test (`parses/tests.rs`) runs four symbol sets and expects a hit wherever another set's last parse of that text agrees on what it read. It counts such hits and requires some (48 on the run I looked at).
- Undoing the change: both property tests fail, and the new test parses 3 where it should parse 1.

## Attack

A fresh subagent got the code and the issue and tried to break it. It found no wrong answer. It checked that symbols are only readable through the recording lookup, and the memo's callers: hover's re-parse, `build_parses`, workspace symbols and the outline cache (rebuilt per copy). It put its confidence at 85–90%.

## Checks

- `cargo fmt --check`, workspace clippy with all features, strict rustdoc for `borzoi`: clean.
- `cargo test -p borzoi`: 1263 unit and 823 integration tests pass.
- `corpus-sweeps.sh lsp`: passed (run before the last two edits, which touched one test's assertion and one doc link).
- Not run: `project-corpus-gate.sh`. Its corpus is other GitHub repositories, which this session can't fetch. The change can only add memo hits, which give the same parse, so the gate's answers shouldn't move.
