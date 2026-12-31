**Verdict: park the branch and restart with a narrower claim that never asks which code page the build passes.**

**1. One cause: yes.** The branch must prove that a build passes no `--codepage`. That's an open set of MSBuild routes, and the verdict has to be carried through folds, diagnostics and file ownership. Every finding is on that proof or its plumbing, except the UTF-32 one, where a code page beats the mark. Round 3's head has the same tree as today's branch, so its findings are unfixed; the escaped name is only documented as out of scope.

The branch also loses answers `main` gives. If `may_pass_codepage` is true, any unmarked file with one valid `é` refuses the project. A `Directory.Build.rsp`, or a quote or `@` in `OtherFlags`, is enough.

**2. Recommended rule.** Leave valid UTF-8 exactly as on `main`. Read a source that isn't UTF-8 only if every non-ASCII byte decodes to its own U+FFFD, and each is inside a comment or an ordinary string.

Such a file has the same tokens at the same places under code pages 65001, 28591 and 20127. `fsc` rejects 1252 and 932 outright.

Check it once, in `DiskCache::read`:
- The lossy text has as many characters as the file has bytes.
- There is no NUL and no `#if` (the raw lexer doesn't know the symbols).
- Every U+FFFD is in a `LineComment`, `BlockComment`, `String`, `VerbatimString` or `TripleString` token.

Otherwise the file is unreadable, as on `main`. `text_of` keeps returning `Option<Arc<str>>`, so folds and diagnostics don't change.

**3. What goes and what stays (estimates)**
- Goes, about 200 production lines: `may_pass_codepage` and its refactor, `ParseInputs.codepage`, `UnknownCodePage`, `member_owner`, `is_known`, `DocumentText`/`Encoding`, and the UTF-16/32 decoder.
- Goes, about 500 test lines: the build-route table and the ownership, spelling and re-encoding tests.
- Stays: `not_utf8`, so that MSBuild's reads still fail; the F#-extension check in `document_text`; and the FCS position test, cut down.
- New: perhaps 40–60 lines.

UTF-16 with a mark could be a separate small PR. I'd drop UTF-32.

**What users lose**
- Against `main`: nothing, by design.
- Against the branch: files with odd bytes in identifiers, character, byte or interpolated literals; files mixing stray bytes with valid multi-byte UTF-8; those with `#if`; and UTF-16/32.

I scanned about 452,000 distinct F# files on this machine, plus a fresh Deedle clone:
- Eight distinct non-UTF-8 files turned up. Deedle's (`VirtualVector.fs` line 574, a `//` comment) meets the byte conditions. So do the other seven, all from the F# compiler's tests. By eye, only `libCodepage.fs` (`type á`) fails the token condition.
- Four were UTF-16, also compiler tests.
- None of 2,647 `.fsproj` files, nor the props and targets beside them, sets `CodePage` or `--codepage`.

**The test.** A closed table against real `fsc`: each container × each byte 0x80–0xFF alone, adjacent stray bytes, and declined rows (`E2 82`, `C3 A9`, identifier, character literal, `#if`, NUL). Each runs with no page, 65001, 28591 and 20127. Where we answer, a name later on the line must have the compiler's range under all four; declined rows must decline. Add the wide pages (1200, 1201, 12000, 12001) to show such a file isn't F# there.

I ran a prototype with SDK 10.0.401: 9 containers × 7 byte patterns, comparing error positions. Every pattern meeting the byte condition had identical positions under all four. `E2 82` and `C3 A9` moved by a column, except in line comments. Every file errored under 1200, 1201 and 12000; I didn't run 12001 or check which errors.

**Could each finding still happen?**
- Round 1, URI spelling: no, there's no separate verdict.
- Round 1, switches through other properties: no, the build isn't consulted.
- Round 1, UTF-32 under 1200: no, declined.
- Round 2, valid unmarked UTF-8 under another page: **yes, exactly as on `main` today.** File it as an issue. The new claim must say it doesn't cover this.
- Round 2, two disk reads: no, one read decides.
- Round 3, escaped property name: no for non-UTF-8 files.
- Round 3, uncertain membership: its example, unmarked UTF-16LE, is valid UTF-8 with NULs, so it stays as on `main`. Same issue.
- Round 3, marked file with a bad byte: no wrong answer, but declined unless the mark is stripped before counting, which I'd do.

**Ran or read.** I ran the scans and the `fsc` probe. The branch, reviews and compiler source I only read. I didn't build borzoi, run its tests or prototype the Rust check. I made no worktree; my scratch folder and `refs/tmp-2468` are removed.
