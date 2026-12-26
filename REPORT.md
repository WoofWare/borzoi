# #1474: how often an unused symbol is refused where `[]` is right

Measured on the last step of #1474 with review round 1 addressed (`48ba2a9`, on 1474d `f75f5c3`), over the six projects of the whole-project check (`nix/project-corpus.json`). All six were comparable, none skipped.

## Method

For every project symbol FCS records a declaration of, in a source the server answers as that project's and that FCS checked without an error, find-references is asked once, without the declaration, over the protocol (corpus-diff's `LspClient`, every source opened). The cursor is the last character of a definition.
- **Where it is asked.** From the implementation's definition where there is one, otherwise from the declaration.
- **Used or unused.** By F#'s own records. A symbol is *used* if FCS reports a use that is not a definition and not compiler-generated, keyed by the declaration it binds.
- **Symbols with a signature.** FCS keys such a symbol twice: its implementation's declaration, and its signature's, by which a later file's uses bind. The two keys are linked by the implementation file's stem, the name and FCS's kind, and the symbol is used if either key is. This is an approximation: two same-named, same-kind declarations in one pair of files would confuse it.
- **An undecided use.** The refusal names a file and a line. On that line I took the first token the search would stop at, and recorded what it is and what FCS recorded there.

The code is in `measurement/` on this branch, a new module in `borzoi-corpus-diff` run by `BORZOI_MEASURE_EMPTY_REFERENCES=<file>`. It is not on the PR branch. The raw table, one line per symbol, is `measurement/measure.tsv`.

7808 symbols were asked: **990 unused** by FCS's account, and **6818 used**.

## Unused symbols (990)

- **609** are refused because find-references doesn't identify the symbol at its own declaration: hover's reason ("can't tell which symbol this is"). These are mostly record fields, members, modules and union-case fields. This is 1474d's refusal, and it predates this change: before 1474d these got `[]` from an unidentified cursor. Nothing in this change moves them.
- **381** are identified. Before this change, each of these got `[]`. Now:

| Project | `[]` | undecided use | unsearchable name | one file searched | no name | list |
|---|---|---|---|---|---|---|
| TypeEquality | 1 | 22 | 0 | 0 | 0 | 0 |
| WoofWare.Expect | 9 | 5 | 0 | 0 | 0 | 0 |
| WoofWare.Incremental | 105 | 50 | 0 | 3 | 1 | 0 |
| WoofWare.LiangHyphenation | 5 | 2 | 0 | 0 | 0 | 0 |
| WoofWare.PawPrint.Domain | 94 | 24 | 48 | 0 | 0 | 1 |
| WoofWare.WeakHashTable | 11 | 0 | 0 | 0 | 0 | 0 |
| **all** | **225 (59%)** | **103** | **48** | **3** | **1** | **1** |

**So an identified unused symbol gets `[]` 59% of the time, and an error 41% of the time (155 of 381).**

The other reasons:
- **Unsearchable name (48):** all active patterns, 24 recognisers `(|ConcreteX|_|)` and 24 of their cases, all in PawPrint.Domain. This is by design: an active pattern is used by other spellings.
- **One file searched (3):** two union cases and a type in a WoofWare.Incremental file that the folds record nothing at, so the single-file fallback answers (#1601).
- **No name (1):** a `new` constructor declared in a signature.
- **A list (1):** `_uint16`, bound in each alternative of an or-pattern (`| Ldarg _uint16 | Ldarga _uint16 | …`). FCS reports each occurrence as a definition, and find-references lists the other five as uses. This is not this change's answer, since it decides only empty lists. It is a question of what an or-pattern's alternatives are to each other, and I have left it.

### What stands at the 103 undecided uses

| Count | What the search stopped at |
|---|---|
| 56 | the name in a **signature file** (`val refl<'a> : …`): no `.fsi` token is ever answered |
| 18 | a **field declared with the same name**, another symbol: FCS records a field definition there, and the resolver records nothing |
| 11 | a **constructor call** of the type (`SetNextEval(…)`). FCS keys it to the constructor, not the type, so the type counts as "unused" here, but F#'s own find-references on a type includes its constructor calls. These refusals are right. |
| 7 | an **interpolated string's fragment** holding the name |
| 5 | **another identifier** ending in `'` (`myers'` beside `myers`), which the search's boundary rule takes as doubtful |
| 4 | **another definition** of the same name |
| 2 | a **member after a dot** that the resolver leaves unresolved (`s.fold`, `x.toList`) |

## Used symbols (6818): `[]` must never occur

**It never occurs: 0 of 6818.** 5907 get a list, 786 the unidentified refusal (as above), and 13 no name.
- **112 of the used symbols got `[]` before this change** and are now refused: 111 as an undecided use and 1 as one file searched. FCS reports uses of each, so every one of those `[]` was false.
- **101 of these are symbols declared in a signature file.** Their uses in later files bind to the signature, and find-references from the implementation never lists them.

## Is there one cheap, certain rule?

**No. The cause isn't the one guessed.** `x.Name` on an unresolved receiver accounts for 2 of the 103. Taking each cause in turn:

- **Signature files (56 of 103): a cheap rule here is unsound.** I tried passing over every `.fsi` in the search, on a scratch build:
  - unused symbols given `[]` go from 225 to 270;
  - but **61 used symbols get `[]`**, which is exactly the false empty this change exists to stop.

  The signature file's mention is what currently stops the search for a symbol whose uses elsewhere bind to its signature. A sound rule would have to know that the implementation and its signature are one symbol, and so list the uses keyed to the signature. That is a real change to the references search (it then lists more, not only refuses less), not a cheap rule.
- **Same-named field declarations (18):** "a declared field name is never a use" reads as certain. But my quick version, which passes over a `RECORD_FIELD_DECL`'s name only, moved none of the 18 (the counts were identical). So these must be union-case fields (`| ByValArray of sizeConst : int * elementType : …`) or another form, and I haven't tested a rule for them. At most it would turn 18 refusals into `[]`.
- **Constructor calls (11):** the refusals are right, as above, and no rule should touch them.
- **Interpolated strings, `'`-suffixed names, a member after a dot (14 together):** each is small, and each would need what the review just removed: an assumption about where a name ends in raw text, or about what an unresolved receiver can be.
  - For `x.Name`, the rule you suggested reaches 2 cases, and it is certain only where the receiver is known to be a value, such as a local or a parameter: member lookup on a value never finds a module's `let`. Where the receiver is itself unresolved, it may name a module, and then `.Name` may be that module's `let`.
  - For `myers'`, "inside an identifier token, a `'` continues it" is certain only as far as our lexer's tokens are FCS's. The damage grid's adjacency cells are what would show it isn't, and they cover `'` against the name only from outside a token.

So the precision on this sample is **59% `[]` for identified unused symbols**, and most of the rest is the signature-file case, which needs the symbol's two declarations joined to fix soundly.

## What was not measured

- Uses outside the project (#175).
- Uses in files FCS checked with errors: their records still count towards "used", but their declarations are not asked.
- Symbols whose declaration FCS records in a file the server answers as another project's.
- Wall time.
