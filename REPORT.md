# Report: `claude/broken-record-fields`, a record field cut short at its own `}` takes nothing past it

Branch `claude/broken-record-fields`: one commit, **`76a3220`**, on `main` at `1880a1e` (see rounds 2 to 5; it was `0b7cca5` on `9f8a24a`), on
`origin/main` at `9f8a24a`. A new change, asked for by the coordinator
after 1055's first review, to go under 1055.

## What `main` did, for plain names

The coordinator asked me to check 1055's three findings with plain names on
`main`:

1. **A later field with no value, then something after the brace**
   (`{ a = b; c = } + y⏎let z = 2`). On `main` the field reads `+ y` as
   `c`'s value, past the record's swallowed `}`. But with `let z` at
   column 0, `main` loses no declaration: the grid on `main` has no loss
   for that cell. So with a plain name this is a wrong tree on broken
   input, not a lost declaration. (1055's operator-named version lost
   `z`; that is 1055's own path.)
2. **`{ a = b; c }⏎    let z = 2`** (an indented `let` after a record with
   a broken later field). `main` loses `z`, where FCS keeps it: the same
   as 1055's 168.
3. **`let!` in a field value** (`{ a =⏎ let! q = g⏎ q }`). **FCS's parser
   accepts this** with a plain name (`fcs-dump ast`: `ParseHadErrors:
   false`), and so do `main` and this branch. With `let!` in a later field
   (`{ a = 1; b =⏎ let! … }`), FCS, `main` and this branch all reject. So
   for plain names there is nothing to do. The 1055 finding is about the
   operator-named path, which FCS rejects there.

## The change

In `parse_record_field`:

- **Name guard.** After the field's name, if the next significant raw token
  is the record's own `}` (`record_closer_next`), report the missing `=` at
  that `}` and end the field. Before, the parser looked at the filtered
  stream, which skips the swallowed `}`, and took the next line's or the
  enclosing expression's tokens for this field's `=` and value.
- **Value guard.** After the `=`, likewise: if the `}` is next, report the
  missing value there.
- **In-place errors.** The field's errors (these two, and the existing
  missing-`=` and missing-value errors) go through
  `push_in_place_recovery_error`, as 1054's FS0609 does. So the binding
  around a record that reaches its own `}` stays clean, and
  `parse_module_let` still takes an indented `let` after it as the next
  declaration, as FCS does. A record that doesn't reach its `}` still
  reports the closer's ordinary error, so its binding stays unclean, as on
  `main`.

**Steps, measured on the grid:**

| version | losses (`main` 926) |
|---|---|
| guards alone | 926 (they fire, but the errors still made the binding unclean) |
| guards' own errors in place | 782 |
| every field error in place | **734** |

Nothing new was lost at any step.

## The grid

New: `crates/cst/tests/all/parser_diff_record_field_grid.rs`, with its row
in `boundaries.tsv` and a line in `tools/cst-grid-base.sh`.
- **Heads**: `a`, `M.a`, `global.a`.
- **Openers**: `seq {`, `{`, `{ r with`.
- **Values**: `b`, nothing, `b; c = d`, `b; c =`, `b; c`, `b; c d`, `b;`, an
  offside `b`, and `b⏎      c`.
- **Followers**: nothing, ` y`, ` + y`, and `⏎  + y`.
- **Cuts at every token end** (`borzoi_cst::lexer::lex`).
- **7 surroundings**: a stray `;` line, a `do ()`, and an indented `let`
  with and without a declaration after it, among them.

The base is `main`'s parser (`tools/cst-grid-base.sh`).

**Result:** no cell differs from FCS (verdict, or tree where both accept),
on `main` or here. Losses: `main` 926, here **734, all of them `main`'s**
(the base check holds, with no exemption). Of the 734, by hand:
- **432**: the dedented `⏎  + y` follower. The whole `let x` is lost even
  for a whole record (`seq { M.a = b }⏎  + y`), so it is a layout gap, not
  about fields.
- **57**: records with no `}` at all (cut short). The closer's error leaves
  the binding unclean, as on `main`.
- **245**: copy-and-update cells. They have their own mechanisms:
  - An offside value after `{ r with a =` breaks the copy-and-update's own
    layout (`expected expression after record field`, then an offside
    diagnostic at the value).
  - The copy-and-update path refuses a `global`-rooted field after `with`
    (`expected a field binding in record expression` at `global`), so
    `{ r with global.a =  } + y` loses `let x` itself.

  Neither is a field reading past its `}`. **These three classes are not
  addressed here**, and need more than this change's rule.

**Plain field lists that reach their `}` keep every declaration FCS keeps**
in this grid.

**The FS0609 grid** (`brace_field_equals_grid`, from 1054) keeps 18 more
declarations here than on `main`, each an indented `let` after a record
with a broken later field. Its manifest lost those 18 lines; its base check,
tree hashes included, holds.

## Mutations

- **The guards without the in-place errors**: the grid shows no
  improvement (926), so the in-place part is what keeps the declarations.
- **The guards removed, in-place kept**: not run separately. The tree
  change for `{ a = b; c = } + y` (no longer reading `+ y` as `c`'s
  value) is not graded by this grid, which counts only verdicts, trees
  where both accept, and lost declarations.

## Commands and results

All under `nix develop --command`; tests under
`setpriv --bounding-set=-dac_override,-dac_read_search`.

| command | result |
|---|---|
| `tools/cst-grid-base.sh` | wrote the base (other grids' base files reverted) |
| `fcs-dump ast` on the two `let!` probes | `{ a =⏎ let! …}` accepted; `{ a = 1; b =⏎ let! … }` rejected |
| our parser on the same two, this branch and `main` | 0 errors; 5 errors (both) |
| `cargo fmt --check`; workspace clippy; `cargo clippy -p borzoi-cst --lib`; `cargo doc` (both feature sets) | clean |
| `cargo test -p borzoi-cst -p borzoi-print -p borzoi-sema` | first run: `brace_field_equals_grid`'s manifest moved (18 losses fewer, above), regenerated; then cst lib 1353, all 4201 (73 ignored); print 55 + 5; sema lib 370, all 1925 (40 ignored) |
| `bash tools/ci/corpus-sweeps.sh cst sema` | all 22 steps ok; no manifest moved |

## Not checked

- The whole-project gate and `cargo test -p borzoi`.
- A grid of broken *values* inside a field (an unclosed parenthesis in a
  value, say) under the in-place rule. Those errors come from the
  expression parser, not `parse_record_field`, so they stay as on `main`.

The trailer is `Co-Authored-By: Claude Opus 5.5`.

## The random search (asked for while the review runs)

**Seed 1055, 20,000 cases.**

**Sources:** 180 of this branch's grid's records (`a` and `M.a`, in
`seq {`, `{` and `{ r with`, five values, three followers, three
surroundings), plus 1,500 windows of the F# corpus (`BORZOI_CORPUS`) around
a line holding a record (`{` with ` = ` or ` with `). Each window runs from
the `let` before it to the next column-0 line, at most 12 lines, between
`let before = 1` and `let after = 2`.

**Edits:** one to three per case, each one of:
- a token inserted from a small pool (`{ } = ; with a b ( ) let x + . 1`,
  a line break, a line break and indent);
- a token deleted, swapped with the next, or repeated;
- the token's line shifted a column or two either way;
- the text cut short after the token.

Tokens at or next to `{`, `}`, `=`, `;` or `with` get weight 4, others 1.

**Compared:** FCS (`fcs-dump`), `main` (`9f8a24a`) and this branch, through
the same ignored test run over each parser (the code is below; it was not
committed). For each case it records FCS's verdict, our verdict, a hash of
our tree, whether both accept with FCS's tree, and the declarations FCS
keeps that we lose. A Python script compared the two runs case by case.

| class | cases |
|---|---|
| FCS accepts | 1,739 of 20,000 |
| valid code newly rejected | **0** |
| broken code newly accepted | **0** |
| another tree in accepted code | **0** |
| a declaration FCS and `main` keep, newly lost | **4** |
| a declaration `main` lost, newly kept | 156 |
| our tree changed on broken input | 421 |

**The 4 losses are one class.** The branch now keeps the indented `let z`
after the broken record, which `main` lost. The next line, a `let y` at an
odd indent (column 1 or 2), is then lost instead. Smallest:

```
module M
let a 1 =
let x = { a = b; c = }
    let z = 2
  let y  3
```

(`main` loses `z` here, the branch loses `y`.) **In the plainest
spelling**, with a whole record, `main` loses that same `y` too:
`module M⏎let a = 1⏎let x = { a = b }⏎    let z = 2⏎ let y = 3`.
`main` and the branch both keep `a`, `x` and `z` and lose `y`; FCS keeps all
four. So the branch reaches a gap `main` already has after a whole record.
The other three cases:
- `let x = seq { a = b; c }⏎    let z = 2⏎ let y = 3`
- `let x = { r with M.a = b; c } + y⏎    let z = 2⏎  let y = 3`
- `let x = seq { a = b; x c } + y⏎    let z = 2⏎ let y ==  3`

Since then the user has ruled (coordinator, `claude/recovery-main-is-no-reference`)
that a parser change may lose what `main` keeps on broken input. These are
reported, not blocked. The counts and the smallest source are in the
commit message.

### The search's code (`crates/cst/tests/all/zz_record_edit_search.rs`, not committed)

```rust
//! A seeded random search (not committed): record-holding sources under one
//! to three small edits, each case's FCS verdict, our verdict, our tree's
//! hash, whether both accept with FCS's tree, and the declarations FCS keeps
//! that we lose, written to `$ZZ_SEARCH_OUT` for comparison between parsers.

use crate::common::recovery::{fcs_units, our_units};
use crate::common::{corpus_root, fcs_ast_batch, fcs_parse_had_errors, par_map};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const POOL: &[&str] = &[
    "{", "}", "=", ";", "with", "a", "b", "(", ")", "let", "x", "+", "\n", "\n    ", ".", "1",
];
const HOT: &[&str] = &["{", "}", "=", ";", "with"];

/// The significant tokens of `src`: byte spans.
fn tokens(src: &str) -> Vec<std::ops::Range<usize>> {
    borzoi_cst::lexer::lex(src)
        .filter(|(_, s)| !src[s.clone()].trim().is_empty())
        .map(|(_, s)| s)
        .collect()
}

/// One random edit of `src`, weighted toward the hot tokens.
fn edit(src: &str, rng: &mut Rng) -> String {
    let toks = tokens(src);
    if toks.is_empty() {
        return format!("{src}{}", POOL[rng.below(POOL.len())]);
    }
    let weights: Vec<usize> = (0..toks.len())
        .map(|i| {
            let hot = |j: usize| toks.get(j).is_some_and(|t| HOT.contains(&&src[t.clone()]));
            if hot(i) || (i > 0 && hot(i - 1)) || hot(i + 1) { 4 } else { 1 }
        })
        .collect();
    let total: usize = weights.iter().sum();
    let mut pick = rng.below(total);
    let mut i = 0;
    while pick >= weights[i] {
        pick -= weights[i];
        i += 1;
    }
    let t = toks[i].clone();
    match rng.below(6) {
        0 => format!("{}{} {}", &src[..t.start], POOL[rng.below(POOL.len())], &src[t.start..]),
        1 => format!("{}{}", &src[..t.start], &src[t.end..]),
        2 if i + 1 < toks.len() => {
            let u = toks[i + 1].clone();
            format!(
                "{}{}{}{}{}",
                &src[..t.start],
                &src[u.clone()],
                &src[t.end..u.start],
                &src[t.clone()],
                &src[u.end..]
            )
        }
        3 => format!("{}{} {}", &src[..t.end], &src[t.clone()], &src[t.end..]),
        4 => {
            // Shift the token's line by one or two columns, either way.
            let line_start = src[..t.start].rfind('\n').map_or(0, |p| p + 1);
            let n = 1 + rng.below(2);
            if rng.below(2) == 0 {
                format!("{}{}{}", &src[..line_start], " ".repeat(n), &src[line_start..])
            } else {
                let indent = src[line_start..].len() - src[line_start..].trim_start_matches(' ').len();
                let cut = n.min(indent);
                format!("{}{}", &src[..line_start], &src[line_start + cut..])
            }
        }
        _ => format!("{}\n", &src[..t.end]),
    }
}

/// Windows of corpus files around a line holding a record: from the column-0
/// line before it to the next column-0 line after it, at most 12 lines.
fn corpus_seeds(limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let files = crate::common::collect_fsharp_corpus_files(&corpus_root()).expect("corpus");
    for path in files {
        let Ok(text) = crate::common::read_corpus_source(&path) else {
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            let record = l.contains('{') && (l.contains(" with ") || l.contains(" = ")) && !l.contains("{|");
            if !record {
                continue;
            }
            let start = (0..=i).rev().find(|&k| lines[k].starts_with("let ")).unwrap_or(i);
            let end = (i + 1..lines.len().min(start + 12))
                .find(|&k| !lines[k].starts_with(' ') && !lines[k].is_empty())
                .unwrap_or(lines.len().min(start + 12));
            if !lines[start].starts_with("let ") {
                continue;
            }
            let window = lines[start..end].join("\n");
            out.push(format!("module M\nlet before = 1\n{window}\nlet after = 2\n"));
            if out.len() >= limit {
                return out;
            }
        }
    }
    out
}

fn grid_seeds() -> Vec<String> {
    let mut out = Vec::new();
    for head in ["a", "M.a"] {
        for opener in ["seq {", "{", "{ r with"] {
            for value in ["b", "b; c = d", "b; c =", "b; c", "\n        b"] {
                for after in ["", " y", " + y"] {
                    for follow in ["let z = 2\n", "    let z = 2\nlet y = 3\n", ";\nlet z = 2\n"] {
                        out.push(format!(
                            "module M\nlet a = 1\nlet x = {opener} {head} = {value} }}{after}\n{follow}"
                        ));
                    }
                }
            }
        }
    }
    out
}

#[test]
#[ignore = "a one-off search"]
fn record_edit_search() {
    let seed: u64 = std::env::var("ZZ_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1055);
    let cases_n: usize = std::env::var("ZZ_CASES").ok().and_then(|s| s.parse().ok()).unwrap_or(20000);
    let out_path = std::env::var("ZZ_SEARCH_OUT").expect("ZZ_SEARCH_OUT");
    let mut seeds = grid_seeds();
    seeds.extend(corpus_seeds(1500));
    let mut rng = Rng(seed);
    let cases: Vec<String> = (0..cases_n)
        .map(|_| {
            let mut s = seeds[rng.below(seeds.len())].clone();
            for _ in 0..1 + rng.below(3) {
                s = edit(&s, &mut rng);
            }
            s
        })
        .collect();
    let rows = par_map(cases.len(), |i| {
        let src = &cases[i];
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("tmp");
        std::io::Write::write_all(&mut tmp, src.as_bytes()).expect("write");
        let json = fcs_ast_batch(tmp.path());
        let fcs_accepts = !fcs_parse_had_errors(&json);
        let parse = borzoi_cst::parser::parse(src);
        let we_accept = parse.errors.is_empty();
        let exact = fcs_accepts
            && we_accept
            && std::panic::catch_unwind(|| {
                crate::common::normalised_ast::normalise_parse(&parse)
                    == crate::common::normalised_ast::normalise_fcs_dump(&json)
            })
            .unwrap_or(false);
        let ours = our_units(&parse);
        let lost: Vec<String> = std::panic::catch_unwind(|| fcs_units(&json, src))
            .unwrap_or_default()
            .into_iter()
            .filter(|u| !u.key.scope.is_empty())
            .filter(|u| !ours.iter().any(|o| o.key == u.key))
            .map(|u| u.key.to_string())
            .collect();
        let tree = format!("{:#?}", parse.root)
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
        format!(
            "{i}\t{fcs_accepts}\t{we_accept}\t{tree:016x}\t{exact}\t{}\t{:?}",
            lost.join(","),
            src
        )
    });
    std::fs::write(&out_path, rows.join("\n") + "\n").expect("write out");
}
```

Run with `ZZ_SEED=1055 ZZ_CASES=20000 ZZ_SEARCH_OUT=<file> cargo test -p
borzoi-cst --test all -- zz_record_edit_search:: --ignored`, once on each
parser (the file and a `mod zz_record_edit_search;` line added to
`tests/all/main.rs`).

## Round 2: the review of `165c30a` (the coordinator's copy, on `6b956d2`)

**Base.** Started from `165c30a`, keeping its credit lines, and
cherry-picked it onto `origin/claude/recovery-main-is-no-reference`
(`0052a41`, the doc change that lets a parser change lose what `main` keeps
in broken code if it brings us closer to FCS). There were no conflicts.
Pushed to `claude/broken-record-fields` (lease over `0b7cca5`).

**The review's two shapes**, on `main` (`6b956d2`) with a broken record and
with a complete one, and against FCS:

| source | FCS keeps | `main`, broken | `main`, `{ a = b }` | branch, broken |
|---|---|---|---|---|
| `let x = { a = b; c }⏎    let z = 2⏎    let w = 3⏎let q = 4` | x z w q | x w q | x z q | x z q |
| `let x = { a = b; c = }⏎  ; let z = 2⏎let y = 3` | x z y | x z y | x y | x y |

In each, the branch loses what `main` loses after a complete record: the
class WoofWare/borzoi#1493 names. The commit message names #1493 for it.

**Both shapes are in the grid** as two more followers
(`ISSUE_1493_FOLLOWERS`). A loss in a cell with either follower that `main`
doesn't have goes in the grid's accepted list, by name. I regenerated the
base over `main` (`6b956d2`).

| | `main` (base) | branch |
|---|---|---|
| differs from FCS | 0 | 0 |
| lines pinned | 1,680 | 1,584 |
| losses kept that `main` loses | | 288 |
| losses new over `main` | | 192 |

All 192 new losses are in cells with the #1493 followers (96 each). There
are no others.

**The search, rerun on this base.** `main` at `6b956d2` against this
branch, seed 1055, 20,000 cases. The counts are unchanged from the run on
`9f8a24a`:
- 1,739 cases FCS accepts: 0 newly rejected, 0 with another tree;
- 0 broken cases newly accepted;
- 156 newly keep a declaration;
- **4 newly lose one**, all #1493's class (the smallest is above);
- 421 trees change on broken input.

On these numbers the branch is closer to FCS overall (156 kept against 4
lost, with nothing else moving). The counts and the smallest source are in
the commit message.

### Commands (round 2)

| command | result |
|---|---|
| example binary over `main` (`6b956d2`) on the four probe sources; `fcs-dump ast` on the same | the table above |
| `tools/cst-grid-base.sh` | wrote the base (other grids' base files reverted) |
| `cargo test -p borzoi-cst --test all -- parser_diff_record_field_grid:: parser_diff_brace_field_equals_grid::` | ok (manifest regenerated) |
| the search, on this branch and on `main` at `6b956d2` | as above |
| `cargo fmt --check`, workspace clippy, `cargo clippy -p borzoi-cst --lib`, `cargo doc` (both feature sets) | clean |
| `cargo test -p borzoi-cst -p borzoi-print -p borzoi-sema` | cst lib 1367, all 4205 (73 ignored); print 55 + 5; sema lib 370, all 1925 (40 ignored); a first run was cut off by a container restart and rerun |
| `bash tools/ci/corpus-sweeps.sh cst sema` | all 22 steps ok |

## Round 3: the review of `901e5e7` (the coordinator's copy, on `1880a1e`)

All three findings were in the grid, and all were real. The branch is now
**`f206b13`**: `901e5e7` amended, credit lines kept, force-pushed with a
lease.

1. **P2: the accepted list was made from whatever failed.** It is now
   written by hand (`issue_1493_loss`). For a cell ending in the two-`let`s
   follower it accepts only the loss of `let w`, and for one ending in the
   `;` follower only the loss of `let z`, each at its exact offset, as
   #1493's. **Mutation:** the name guard also swallows the rest of the file.
   The grid then fails, listing among others the loss of `let q = 4` in 24
   two-`let`s cells, which the list doesn't excuse.
2. **P2: the grid didn't check what the change is for.** New:
   `fields_past_their_closer`. For each `RECORD_EXPR` whose `{` has a
   matching `}` among the lexer's braces, no `RECORD_FIELD` may end past
   that `}`. It's a hard assertion after the base check, so a run over
   `main` still writes its base. **Mutation:** both stops disabled, in-place
   errors kept. Before this change the grid passed; now it fails with "324
   record fields read past their record's `}`".
3. **P3: each cell asked FCS and parsed twice.** `grade` now takes one FCS
   answer and one parse and calls `assert_verdicts_match_on`, as
   `parser_diff_brace_field_equals_grid::grade` does.

The cells are unchanged, so the base and manifest are too. Commands for this
round:
- `cargo fmt --check`: clean.
- Workspace clippy: clean.
- `cargo test -p borzoi-cst --test all -- parser_diff_record_field_grid:: parser_diff_brace_field_equals_grid:: all_case_groups`:
  3 passed.
- Both mutations, as above.

I didn't rerun the full suites or sweeps this round. The round changes only
the grid's own file, and the parser is `901e5e7`'s.

## Round 4: the review of `c08123b`

One finding, real: `issue_1493_loss` was written by hand but still filtered
`entries`, so a new loss of `let w` or `let z` in any cell with those
followers excused itself. The cut `let x = { r with` before the two indented
`let`s, where both parsers keep `w`, was one such cell. And the stale check
on a list built from what diverges could never fail.

**Fixed.** The branch is now **`acd12dd`** (`c08123b` amended, credit lines
kept; pushed with a lease).
- **The 192 lines are pinned** in
  `crates/cst/tests/manifests/record_field_grid.accepted.txt`. Its header
  names WoofWare/borzoi#1493 and `docs/parser-recovery-oracle.md`, "What
  recovery must match", and says it is written by hand.
- **A new helper**, `corpus_manifest::read_accepted(name)`, reads
  `tests/manifests/<name>.accepted.txt` for any grid. Nothing writes it:
  `BORZOI_UPDATE_MANIFESTS` touches only the grid's own manifest.
- **The test passes the file's lines as they are** to
  `check_no_worse_than_base`. So a pinned line that no longer diverges fails
  as stale, and a loss not pinned fails as worse.
- **`issue_1493_loss` stays as a second check**: every pinned line must be
  that shape (the `let w` of a two-`let`s cell, or the `let z` of a `;`
  cell), so the file can't grow by something else.

**Mutations:**
1. **Lose `let w` in the cut `{ r with` cell.** The parser swallows the rest
   of the file after that `with`. The grid fails: "1 cells of
   `record_field_grid` diverge from FCS where `main`'s parser agrees with
   it: `"module M\nlet x = { r with\n    let z = 2\n    let w = 3\nlet q = 4\n" | loses module[0]/Let@44`".
2. **A pinned line that no longer diverges.** A targeted parser fix for one
   of the 192 isn't available, so the stand-in is an edit to the file. It
   pins the shape-correct line for that same cell's `let w`, which both
   parsers keep. The grid fails: "accepted regressions of
   `record_field_grid` that no longer diverge; delete them: … `Let@44`".

Both were restored.

**1055** needs no accepted file. Rebased on this branch, its grid has no
loss over its base (below, in 1055's report), so `read_accepted` isn't
called there.

Commands for this round:
- `cargo fmt --check`: clean.
- Workspace clippy: clean.
- `cargo test -p borzoi-cst --test all -- parser_diff_ all_case_groups`:
  3,272 passed, 3 ignored.
- Both mutations, as above.

## Round 5: the review of `a15fb66` (a real parser defect)

The finding was real. In `let x = { A = { a =⏎              }; B = 1 }`
the lex filter gives the inner field's `=` an empty block at the `}` (a
`BlockBegin` and a `BlockEnd`), and the stop at the raw `}` returned with
both unread. Our tree then had the inner record run to the end of the
binding: `B` lost, five errors. `main` keeps both fields and reports one
error.

### The fix, and the first version of it, which was wrong

**First version:** at both stops (after a name, after an `=`), read *every*
virtual token at or before the `}`, on the argument that nothing outside
the record could be there. **The new grid dimensions disproved that.**
With the `}` on the next line, left of the record's column, the lex filter
also ends the blocks around the record at that `}`. Reading their
`BlockEnd`s broke the binding: `let x = { M.a =⏎      }⏎let z = 2` lost
`let z`, which `main` keeps. 1,925 cells were worse than `main`.

**The fix as committed** (`eat_virtuals_before_closer`) reads a
`BlockBegin` at or before the `}`, and only the `BlockEnd`s that close
blocks it read there. That is exactly the empty block the field opened.
Any other virtual token is left for its owner. It reads them with
`eat_zero_width_virtual`, as zero-width `ERROR`s that leave the raw stream
(and the `}`) where they are. An earlier attempt with `bump_into` drained
the swallowed `}` too ("unsupported token RBrace rewritten by LexFilter").

On the review's case: 1 error, both fields kept. The stop after a *name*
(`{ A = { a = 1⏎ c⏎ }; B = 1 }`) and a lone separator (`{ A = { a = 1;⏎ }; B = 1 }`)
were checked by hand: both keep `B`, with 1 and 0 errors.

### The grid

**New dimensions**, as asked:
- `CLOSERS`: the `}` on the last field's line, or on the next line at the
  record's column, two left of it, or two right of it.
- Values with each field on its own line (`@`), the last whole, cut after
  `=`, or with no `=`.
- `OUTERS`: the record alone, or as the first field's value of
  `{ A = …; B = 1 }`.

**Fields kept are compared** as well as declarations. `fields_lost` takes
each FCS `SynExprRecordField`'s name start and checks that one of our
`RECORD_FIELD`s starts its name there. A field FCS keeps and we don't is
pinned as `loses field@<offset>`, and held to the base like a declaration.
This is the invariant's check: the record's other fields, and those of the
record around it, are all kept, unless `main` loses them too.

**The base** was regenerated over the parser this sits on (`HEAD~1`,
`1880a1e`).

**Results:**
- No cell differs from FCS.
- No field is lost that `main` keeps.
- 2,988 declarations `main` loses are kept.
- 1,800 more #1493-shaped losses appeared in the new cells. Every one is
  the shape `issue_1493_loss` writes (checked by script), and they are
  added to the pinned file, now 1,992 lines.
- The reach check holds on every cell.

**Mutation:** with the block-reading taken out at both stops (`a15fb66`'s
parser), the grid fails. With the stale check on, it fails as stale first,
since some pinned lines stop diverging. With the stale check disabled for
that one run, 2,688 cells lose a field `main` keeps, among them
`{ A = seq { M.a =⏎ … }; B = 1 }`'s `B`.

### The search again

The search now breaks the line before a random `}` (indent 0 to 16) in half
of all edits, and records the fields FCS keeps that we lose. Seed 1055,
20,000 cases, `main` (`1880a1e`) against this branch:

| class | cases |
|---|---|
| FCS accepts | 3,102 |
| valid code newly rejected | 0 |
| broken code newly accepted | 0 |
| another tree in accepted code | 0 |
| a field newly lost | 0 |
| a declaration newly lost | **1** (#1493's class) |
| a declaration or field newly kept | 137 |
| our tree changed on broken input | 307 |

The one loss: `module M⏎let a = 1⏎let x = { a = b; c =⏎             }⏎    let z = 2⏎⏎ let y = 3`.
The branch keeps `z`, which `main` loses, and loses `y` at column 1, which
`main` loses after a whole record too.

### Commands (round 5)

| command | result |
|---|---|
| example binary on the review's case and three neighbours | as above |
| `tools/cst-grid-base.sh HEAD~1` | wrote the base |
| the grid: first fix | 1,925 worse than `main` (offside `}`) |
| the grid: second fix | 1,800 worse, all #1493-shaped; pinned; then ok |
| the mutation | as above |
| the search, both parsers | as above |
| `cargo fmt --check`; workspace clippy; `cargo clippy -p borzoi-cst --lib`; `cargo doc` (both feature sets) | clean |
| `cargo test -p borzoi-cst -p borzoi-print -p borzoi-sema` | cst lib 1369, all 4217 (73 ignored); print 55 + 5; sema lib 370, all 1925 (40 ignored) |
| `bash tools/ci/corpus-sweeps.sh cst sema` | all 22 steps ok |

**For the reviewer:** the grid's manifest and base are now about 19,000
lines each, from the new dimensions.
