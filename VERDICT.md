**Verdict:** keep #2152, but restart it with a smaller rule. I prototyped that rule: 40 added lines in the parser, against the branch's 230 added and 126 removed.

**Common cause:** the check reports an error mid-parse, before it knows whether other code will report the same number. So it needs a condition for every other reporter. Separately, it uses our layout to guess where F# ends a directive.

**Rule:** when the argument loop stops at a non-`INT32` number or `..`, before any LF after the `#`, and the directive isn't named `light` or `indent`, remember the number's span. After the parse, report it only if no parser error starts between the `#` and the number's end.

**Goes:**
- `DirectiveNumbers`, `reported` and the raw-cursor check
- `literal_value_error` and the whole `classify_number` refactor
- `fsharp_lexer_reads_directive` and its tests
- the allocation test

**Stays:** the token list, the same-line check (LF only) and the name check.

If you keep the branch instead, note that the doc comment for `fsharp_rejects_in_directive` sits on `DirectiveNumbers`.

**What users lose:**
- Numbers after any `light`/`indent` directive stay accepted, including `#light "yes" 1L`, which the branch catches.
- A bad number after another error in the same directive is reported only once that error is fixed.
- As on the branch, an indented number on a later line stays accepted.

**Test:** one closed grid against FCS, for `.fs` and `.fsi`: context × directive head × gap (including lone CR, CRLF, comments) × number × ending. Assert:
1. Our error never appears where F# accepts.
2. Our error never shares a start with another error.
3. Every F#-rejected file we accept is in a named class.

My version had 91,854 cells: no violations of 1 or 2, and 5,684 files rejected solely by the new error. We accepted 5,402 that F# rejects, but I only printed these, so the real test must name the classes: later lines, `light`/`indent`, `#foo do 1L`, `#foo ;` then a tab or CR, and glued text such as `#foo1L` in a type body.

**Could each finding recur?**
- **Round 1:** `#light`: no, by the name check. Lost range errors: no, the number is still parsed normally. `2147483648l`: still wrongly rejected, left to #2459. Grid tolerance: only if assertion 3 is omitted.
- **Round 2:** all three came from consuming more arguments or filtering `#indent` in the harness. This does neither. `#foo 1 -1uy` remains #2459.
- **Round 3:** no. The check is same-line only, and signatures need no special case.
- **Round 4:** double classification: no, literal code is untouched. Binder types: a sema test matter; keep the branch's test.
- **Round 5:** `#foo type 1L`: no added error. Double classification: no. Binder types: as round 4.
- **Round 6:** lone CR: fixed. Abandoned type body: one error.

**Ran:** the branch's directive tests plus my grid and probes, on the prototype. Two manifest tests fail as expected: 25 lines move. The 10 I viewed only lose our second error after an out-of-range argument; F# rejects all 10. That failure stops the main grid test before its verdict assertion; the assertion passed on my first version, which reported more duplicates.

**Only read:** the branch's own code (not run), issues, review records, F#'s grammar and lexer. I didn't run sema tests.
