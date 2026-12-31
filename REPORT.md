# #1254 step 4: the hunt for wrong answers

**Found: no wrong answer.** A fresh subagent was given the diff and the round 4
findings, but not my reasoning. It drove the server over 49 hand-written project
shapes. At every character position, each definition and hover the plain server
gave equalled the answer of every server told one assignment of the undecided
names (all 2^k of them). It never answered in code that any assignment skips.

## What it tested

The parked step 4 (`claude/parked-definition-over-symbol-sets-1254`, 55c6faff),
plus my local, unpushed fixes for round 5's findings 2 to 4: the request's env is
looked at before the SDK is searched for; a cached fold is used only where it was
folded against the request's env, and fills that env in; the cancellation test
requires `seen == at`. It did not test the definition-alone sketch. The new step 4
gets its own fresh review before it is pushed.

## How

The test is `hunt_test.rs` beside this file, as module `hunt` of `crates/lsp/tests/all`.
- Each project is SDK-less, with `<DefineConstants>FOO</DefineConstants>` and one to
  three Compile items. `FOO` is decided defined and `BAR` decided undefined. The
  undecided names are drawn from `NET8_0`, `TRACE`, `NULLABLE`, `NET472`,
  `NET6_0_OR_GREATER` and `NETSTANDARD2_0`.
- Per project: a plain server, one told server for each assignment of the names it
  mentions (`with_assumed_symbols`), and a server holding each file alone.
- At every character, end of line included, of every file: `definition::handle`,
  then `hover::handle`. Each plain answer must equal every told server's, except
  for "No definition available" explanations. Two exceptions were checked rather
  than skipped:
  - a "Depends on the build's `#if` symbols" hover, only where every told
    definition is the same and not none, and two told hovers differ;
  - in a file with no `#if`, the hover the file gets alone.
- A small preprocessor in the test marks the lines each assignment skips, and any
  plain answer on such a line fails.
- Variants: `HUNT_FOO=1` puts `#if FOO` into every file without an `#if`, so the
  single-file exception can't apply. `HUNT_EDIT=1` runs one long-lived server
  through the shapes as edits in both orders. `HUNT_HOVER_FIRST=1` asks hover first.

## Shapes

- **Tuples and lists:** a tuple comma or element, the first element, a list element.
- **Records:** a field, in the type and in the construction.
- **Opens:** two-way `open`; a one-branch `open` that shadows; `[<AutoOpen>]`
  shadowing; operators and `id`.
- **Modules:** a whole nested module, twin nested modules, twin top-level modules,
  `module rec`, twin namespaces used from later files.
- **Types:** union cases with match arms, twin record types used across files, an
  abstract member, twin class members, doc comments, a split type annotation.
- **Functions and expressions:** a parameter, `let rec … and`, a match arm, an
  expression body, an argument, a list comprehension, an active pattern,
  union-case and variable patterns.
- **Attributes:** a whole attribute, and inside `[< … >]`.
- **Conditions:** nested `#if`, `&&`, `||`, `!`, `#elif`, names read only under
  another name, comments on the directive line, indented and tab-separated `#if`.
- **Text forms:** CRLF, `#if` inside a string or a comment, `///` on one branch or
  both, an XML `<param>` on one branch.
- **Larger cases:** a 3-file chain over two names, 5 names (32 sets), 6 names (past
  the limit).

## Counts

| run | project runs | positions | plain answers | answers compared | violations |
|---|---|---|---|---|---|
| main, with the edit sequence | 143 | 19,377 | 1,838 | 2,655 | 0 |
| hover asked first | 143 | 19,377 | 1,838 | 2,655 | 0 |
| `FOO` in every file | 42 | 5,538 | 508 | 822 | 0 |

No told server refused its project.

## What it didn't reach

**It missed the split path** that the independent review found (`A.`, then `a` in
both branches of an `#if`), which needs the skipped-code check. In the version it
tested the check is in place, so the shape couldn't fail. It also had no such
shape.

## Seen along the way, not violations

- The plain server answers at about 9% of positions. It declines, for example, at
  `M0.a` where the branches declare `a` on different lines, and at the comma of a
  tuple whose type depends on the set.
- The single-file fallback never answered a position whose meaning depends on the
  set.
- **A told server's hover on a tuple** includes the skipped text in its snippet,
  and its range covers the skipped and directive lines: the cursor on `#if NET8_0`
  gets the tuple's hover. This isn't about symbol sets: a project with no undecided
  names does the same. It may be worth an issue.
