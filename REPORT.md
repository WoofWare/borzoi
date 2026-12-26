# Report: 2b round 2, the lex filter records each token it swallows (#2)

**Branch:** `claude/swallowed-tokens-2b`, one commit `da2b9786` on `6a41e83d` (2a). Started from
review round 1's head `f228960e`; its two credit lines are kept.

## Finding 1 (P2): positions of dropped tokens held to FCS's `*_IS_HERE`

**Shown first:** these mutations of the product's recorded position passed the round-1
property:
- the review's index 11 → 9;
- my own: recording a `)` two filtered tokens early;
- recording two dropped tokens at one place in reverse.

The round-1 property only checks partition and source order, and `parse_fcs_parser_stream`
threw the `_IS_HERE` tokens away.

**Fix:**
- `parse_fcs_parser_stream` keeps `RPAREN_IS_HERE`, `RBRACE_IS_HERE`, `TYPE_IS_HERE` and
  `MODULE_IS_HERE`. It panics on any other non-block `_IS_HERE`; pars.fsy and LexFilter.fs
  have no other.
- `common::swallowed::with_swallowed` puts each recorded dropped token back into our
  normalised stream as that same `_IS_HERE`, at its `filtered_index` and with the raw token's
  span.
- The existing comparison (`filtered_streams_at`, used by every lex-filter fixture at every
  version band) now holds kind, order, place and span of every dropped token, virtual tokens
  included.
- New fixtures in `lexfilter_diff::closers`: `let x = (fun x -> x)⏎` and
  `let x = ({ a = 1 })⏎`, the review's two cases.

**Held by (mutations of the product, each reverted):**

| Mutation | Result |
|---|---|
| Record each `)` at `filtered_index − 2` | 63 lex-filter tests fail, the new lambda fixture among them |
| Sort entries at one `filtered_index` in reverse source order | `two_closers_dropped_at_one_place_keep_their_order` fails |
| Leave the `type` drop unrecorded | `a_paren_and_a_type_are_swallowed_in_place` fails, as before |

**The unwind, listed exactly:** no lex-filter fixture has an expression-context unwind that
pops anything before a `type` or `module`: all 229 lex-filter tests pass with the
comparison. Where the unwind does pop, FCS closes a block there that ours leaves open. So the
*filtered* streams already part before the dropped token, and the corpus grading below pins
it as a filter divergence.
- In the corpus, 33 files: 18 with `ours MODULE_IS_HERE fcs OffsideBlockEnd`, and 15 with
  `ours TYPE_IS_HERE fcs OffsideBlockEnd`. For example `src/FSharp.Core/array2.fs`, `local.fs`
  and `prim-types.fs`.
- Five more files part at a dropped token's place where the filtered streams differ for
  another reason. Two have `ours Hash fcs TYPE_IS_HERE`/`MODULE_IS_HERE` at the start: a `#`
  directive FCS skips (`tests/fsharp/core/members/absil.fs`, `console/console2.fs`). One each
  has `RBRACE_IS_HERE` or `MODULE_IS_HERE` against `OffsideRightBlockEnd`, and
  `OffsideBlockSep` against `TYPE_IS_HERE` in `neg69.fsx`.

  So the stated condition: a dropped token's position is checked up to the first place
  where the filtered streams part, and not after it.

**Over the corpus, cheaply:** yes.
`parser_corpus::swallowed_tokens_sit_where_fcs_reads_them_over_the_corpus` is new, ignored,
and runs in the `cst parser-corpus` sweep step.
- It makes one `tokens-lexfilter-internal-batch` request per file, through the existing
  pool: about 55 s wall-clock on this 4-core machine, about 1½ CPU-minutes on our side.
- It compares the same streams at the default version, and pins each file in
  `tests/manifests/swallowed_tokens_corpus.txt` with where they first part
  (`common::swallowed::parting`).
- Of 6,769 files, 5,358 agree throughout and 11 are not UTF-8.
- In 1,400, the filtered streams part first. The commonest first differences:
  - a block end at another span (484);
  - FCS's `ADJACENT_PREFIX_OP` for a glued `&` (207);
  - a folded sign, e.g. `ours Minus fcs Int32` (206);
  - `BAR_JUST_BEFORE_NULL` (188).

  These are mostly token rewrites FCS's filter makes and ours leaves to the parser. The
  dropped tokens after that point are unchecked in those files.
- In **no** file does only a dropped token's place differ (`dropped@`).
- The new manifest is listed in `.gitattributes` for the keyed merge driver.

**Is it easier in 2c?** No. It's the same FCS request, and in 2b it sits beside the existing
lex-filter differential. 2c compares terminal names, including the `*_COMING_SOON` copies,
which is a superset; 2b's check is the lex-filter-level one 2c builds on.

**Side effect, checked:** `filtered_stream_divergence` (the declaration-pair grid's sweep)
now reports through `parting`, with `stream@<i>` counting filtered tokens as before, and a
new `dropped@<i>`. On my first try the index counted the put-back markers and 407 grid lines
moved by +1. I changed it to count filtered tokens only, so a line moves only where a dropped
token parts a cell first. `decl_sequence_grid_streams.txt` doesn't move.

`lexfilter_corpus.rs` (the ignored diagnostic) also puts dropped tokens back, so that its
histogram doesn't fill with `_IS_HERE` lines. I didn't run that diagnostic.

## Finding 2 (P3): a zero-width raw entry before a dropped token

**Shown first:** `a_zero_width_entry_before_a_dropped_token_is_stepped_over` builds
`RawTokens::from_active(")", [(Err(Unknown), 0..0), (Ok(RParen), 0..1)])`. Before the fix
it panicked: "a swallowed token is one raw token, dropped in source order".

**Fix:** the cursor moves on until it reaches the entry with the dropped token's span, or
passes the token's start; the assertion stays. It's still forward-only, so
`placing_dropped_tokens_reads_the_raw_table_once` still holds.

## Product vs test-only

- **Product:** unchanged from round 1, except the cursor in `Filter::swallow`, which runs only
  when `filter_collect_swallowed` asks for the log. The parser's path returns before it.
- **Test-only:** everything else in this round.

## Commands (all in `nix develop`; tests under `setpriv --bounding-set=-dac_override,-dac_read_search`)

On `da2b9786`:
- `cargo fmt --check`; workspace clippy (`--all-targets --all-features -D warnings`);
  featureless `cargo clippy -p borzoi-cst --lib`; both `cargo doc -p borzoi-cst` runs
  (`-D warnings`): ok.
- `cargo test -p borzoi-cst`: 1348 unit and 4171 integration tests pass.
- `bash tools/ci/corpus-sweeps.sh cst`: all 13 steps ok. `parser-corpus` runs 3 tests now,
  the new corpus grading among them.
- An earlier gate run on the first version of this round failed `decl-sequence-streams`
  (the 407 +1 index moves above). That's fixed in this commit.

- I didn't rerun `borzoi-sema`'s or `borzoi`'s suites in round 2. The only product change is
  on the logging path, which neither reaches. In round 1 they passed, apart from the two
  failures 2a's update fixed.
