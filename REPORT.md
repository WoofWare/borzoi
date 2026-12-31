# Report for 2081c: publish nothing that depends on code F# may not have checked

Commit: `0ac5fe4c7d61604e4752ddc4c7e038ae8d405040` on `claude/undecided-forms-2081c`.
It is one commit on `main` at `00a4221e`. The rebase had one conflict, in the list of modules in
`oracle-harness/src/lib.rs`: `main` added `executable` where I add `covering`. I kept both.
`main` has since gained `9dddaa8f`, a parser fix. This commit merges with it without conflicts, but I
haven't run anything on the two together.
It stands on `main` alone, so 2081b and 2084a can go on top of it.

## Result

- The five remaining cases are closed: we give no type in any of them.
- More cases turned up under the same rule, and they are closed too.
- Some mistakes that F# rejects need new rules. I didn't add those. They are listed below.
- One gap needs your decision, because closing it would cost 69 more answers in the corpus.
- In everything I compared with F#, no answer became wrong. We publish nothing that `main` doesn't.
- The corpus loses 93 of 25,426 answers when each file is inferred on its own, and 41 of 20,283
  by directory. It gains none. You asked to hear before this goes above about 150.

**The rule.** If we can't tell whether F# checks some code, we publish nothing from inside it, and
nothing outside it that depends on it.

**How it works.** Knowing less can make us say more: `int e` has type `int` if we don't know what
`e` is, but not if we know that `e` is an `obj`. So we infer such a file twice, once assuming that
F# checked the code and once assuming that it may not have, and publish what both give. The first
of these is exactly what `main` does. Files without such code are still inferred once.

## The cases

The five that were left:

| Case | Example |
|---|---|
| A union case gets the wrong number of fields, or a field by name | `Two (1, mono p, 1)` where `Two` has two fields |
| F# rejects the pattern of a `let` and drops the `let` | `let (:? int) = q in 1` |
| A parameter that only code inside such an expression would fix | `let f p = let v = both u (fun z -> mono p) in p` |
| A later use of a function that F# drops for its parameter's pattern | `f 1` after `let f (:? int) = 1` |
| An expression is checked against a type variable that the function declares | `if b then r else (1, mono p)` where `r: 'r` in `let f<'r> ...` |

Found since, under the same rule:

| Case | Example |
|---|---|
| The fields of a case that has the wrong type, if F# might convert it or applies it as a function | `if b then box 1 else A (mono p)` |
| Types and binders inside a `match` with a pattern that F# rejects | `match q with [ 1; "a" ] -> 1 \| _ -> 2` |
| What comes before a rejected `let`, or before an `if` without an `else` that doesn't fit, when F# checks them in one go | `let k = 1` then `if b then ()` where a `string` is expected |
| A `use` or `let rec` whose pattern isn't a name | `let rec (x, y) = (1, 2)` |
| A byte string in a pattern | `fun "s"B -> 1` |
| The body after `(())` | `fun (()) -> "s".Length` |
| A qualified name in a binding | `let v.Y z = 1` |

## Checked both ways

**What we give up is what we can't decide.** I compared this with `main` and with F# over 43 sets
of generated programs, most of them nested several levels deep. The numbers are answers that we no
longer give:

| | F# disagreed with `main` | F# agreed with `main` |
|---|---|---|
| Types | 2,145 | 5,173 |
| Binders | 3,757 | 11,617 |
| Members | 11,421 | 6,880 |
| Types before a dot | 12,714 | 7,425 |

I read a sample of the right-hand column. Each was a shape where we can't tell what F# does: a tuple
or a case against another known type, a case applied as a function, a field given by name, or a
pattern that F# sometimes rejects. Most are in functions that F# reports errors in.

I ran this comparison just before the last two changes. Those are the `use` and `let rec` row
above, and the clean-up under "Mutations".

**No type or binder is wrong in those sets.** 20 members and 139 types before a dot still are. They
are known problems of other kinds: the member doesn't exist, a declared type variable was
wrongly fixed earlier (2081b's area), #2139 and #2230.

**Nothing outside these cases loses its answer.** Four tests check this:

- `caution_leaves_what_is_outside_a_form`: if the code inside mentions nothing outside, we lose
  only answers from inside.
- `caution_takes_away_only_so_many_answers`: exact counts for programs that are easy to get wrong.
- `KEPT` in `infer_inside_diff`: eight programs where we must still answer.
- `caution_only_takes_answers_away`: we never publish more than `main`. It also checks that we
  never skip a second inference that would have changed something.

## The search for wrong answers

I gave one subagent the code and the issue, but not my reasoning, and asked it to break the
change. It worked for about 48 minutes, generated about 30,000 functions, and compared an earlier
version of this commit with F# and `main`.

| What it found | Now |
|---|---|
| A rejected `let` also drops the code that F# checks in one go with it | closed |
| So does an `if` without an `else` that doesn't fit | closed, except `if ... elif ...` (see "Your decision") |
| Byte strings, `(())` and qualified names in patterns | closed |
| `main`'s answers were given up for the first argument of a call to a generic function | they are kept again |
| They were also given up for an annotated pattern in a `match` that fits | kept, if we understood everything up to there |
| Inference took cubic time in the number of declared type variables and expressions: 27 s on its worst file | 1.7 s (`main` takes 0.85 s) |
| Declarations that F# rejects for other reasons | open, listed below |
| Harmless patterns such as `x \| x`, lists and records in a lambda or `let` still lose answers | open, listed below |

It tried these too, and found nothing: 8,000 random ill-typed programs, 2,088 programs with two such
expressions, parameters with constraints, 104 projects of three files, and a search for panics. It
checked incremental reuse only by reading the code.

After the fixes I ran its programs again. The answers that are still wrong are all in the
declarations listed next.

## Your decision

**Should we also drop the types before a `match` with a rejected pattern, or before an `if ... elif ...`
without a final `else`?** If F# rejects one of these at the end of a function, it also drops the
types of the `let`s before it. We still publish those.

Closing it would lose 69 more answers, 162 in all, which is above your limit. All 69 are in valid
code, where we just can't tell that the pattern is fine. I left it open and recommend leaving it.
In these programs F# did check the code and get the type we publish. It only throws the result away.

## Left open: each needs a new rule

- **Local declarations that F# rejects:** `g<'a, 'a>`, constraints that don't hold, a type variable
  that isn't declared, a local active pattern definition, `use x = 1`, `let rec x = x`.
- **Module declarations that F# drops:** partial or multi-case active patterns with the wrong result
  type, two modules with the same name, `exception E = Missing`, an enum with a bad constant,
  `[<Measure>] type W = P of int`.
- **Answers we could win back:** lambdas, functions and `let`s with harmless `|`, `&`, `as`, list,
  record or annotated patterns.
- **#2084, first part:** the valid program `let f p = A (if true then (p, 1) else ("s", 1))` still gives
  `string`, and F# gives `obj`. That is for 2084a. The second part, the wrong number of fields, is
  closed here.
- **#2139, #2230 and #2248** are as before.

## What the corpus loses

| | `main` | now | lost |
|---|---|---|---|
| Each file alone | 25,426 | 25,333 | 93: 55 types before a dot, 18 members, 16 types, 4 binders |
| By directory | 20,283 | 20,242 | 41: 19 types before a dot, 7 members, 15 types |

29 lines of `infer_corpus_dump.txt` move. No other manifest does.

| File | Alone | By directory | Why |
|---|---|---|---|
| `fsyaccdriver.fs` | 2 | 2 | a tuple given to a function whose type we don't know |
| `il.fs` | 11 | 11 | the same |
| `ilwrite.fs` | 10 | 0 | the same, and lambdas |
| `tests/fsharp/tests.fs` | 16 | 0 | a tuple in a place whose type we don't know |
| `infos.fs`, `ServiceXmlDocParser.fs` | 3 | 0 | the same |
| `NameResolution.fs` | 10 | 0 | a lambda or a case given to a function or method whose type we don't know |
| `ilreflect.fs`, `MethodCalls.fs`, `printf.fs`, `RoslynHelpers.fs`, `EncMethodDebugInformationTests.fs`, `RuntimeAsyncReraiseOwnership.fs` | 10 | 4 | the same |
| `OverloadResolutionRules.fs` | 0 | 1 | the same |
| `Regression01.fs`, `TwoAtOnce01.fs`, `recordPatterns02.fs`, `structRecordPatterns02.fs`, `E_UnionPattern02.fs`, `DetupleArgs.fs`, `TestFrameworkHelpers.fs` | 20 | 15 | a `match` whose patterns F# might reject. Only types and binders are lost |
| `activePatterns07.fs` | 2 | 2 | a parameter's pattern that F# might reject |
| `ServiceAssemblyContent.fs`, `UnicodeLexing.fs`, `CompilerAssert.fs`, `ProjectGeneration.fs`, `date.fs` | 9 | 6 | another expression whose expected type we don't know |
| `async.fs`, `observable.fs` | 0 | 0 | no answer changes, only the recorded reason why a binding is incomplete |

For an earlier version, which lost 80, I asked F# about each. It had 78 of them, and `main` was wrong
about the other two (`MethodCalls.fs:2183`). I haven't asked again for the rest.

**Time.** Inferring the compiler's 480 files takes 2.7 s, and 2.1 s on `main`.

## Mutations

I broke the code in 94 ways and ran the tests of this change on each. 77 were caught and 17 survived.
I looked at every survivor:

- **13 needed a test.** I wrote a program for each and checked that `main` gets it wrong, or that we
  must keep its answers. Seven are new in `FOUND`, one replaces a program there that tested
  nothing, one is new in `KEPT`, and three are in `caution_takes_away_only_so_many_answers`.
- **3 were in code that did nothing.** I deleted that code: a special case for a union case under a
  `let` pattern, a check for dropped functions before a dot, and a separate function for `else`
  branches. The mutated code gave the same answers as the real code in all the generated programs
  that I compared.
- **1 is still not caught:** `any_older_unioned` in `Gen::is_made_for_call`. It can only make us say
  less. Every program that I tried is already covered by the check after it.

I then ran the 14 that are left of those 17 again:

| Mutation | Result |
|---|---|
| Skipped code does not count as uncertain | caught |
| Alternatives drop a `match` | caught |
| Named fields not asked | caught |
| A case that has the wrong type is never known to be skipped | caught |
| A taken-apart function type from outside not tainted | caught |
| A branch in uncertain code not checked against `unit` | caught |
| Types known after a declared type variable is fixed | caught |
| Types known after two declared type variables are made equal | caught, once I had swapped two programs in `FOUND` |
| A function dropped for a parameter drops the chain | caught |
| `(())` accepted | caught |
| A call's type variables taken for new in later arguments | caught |
| A call's type variables taken for new inside its argument | caught |
| A call under a pattern taken to have a new type | caught |
| A type variable older than the call taken for new | **not caught** (see above) |

I didn't rerun the 77 that were caught. The tests that caught them are still there.

## Commands and results

All through `nix develop`, and the tests with `setpriv --bounding-set=-dac_override,-dac_read_search`.

| Command | Result |
|---|---|
| **On the final commit** | |
| `cargo fmt --check` | passes |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings`, and `-p borzoi-sema --lib` without features | no warnings |
| `cargo doc --document-private-items`, for `sema` and `oracle-harness` with all features, and `sema` without | no warnings |
| `cargo test -p borzoi-sema --lib` | 374 passed |
| `cargo test -p borzoi-oracle-harness` | all passed |
| `--test all -- infer_inside infer_assumption infer_class infer_incremental infer_project fcs_dump_unresolved all_case_groups` | 40 passed |
| `corpus-sweeps.sh infer-corpus-dump` | passes |
| **On `c5bd71b2`, the same change before the last rebase** (the sweeps and grids started on `9a89ba1c`, which only has two test programs in the other order) | |
| `cargo test -p borzoi-sema --test all` | 1,941 passed |
| `corpus-sweeps.sh` for `infer-corpus-diff`, `infer-corpus-dump`, `infer-incremental`, `infer-extension-damage` | pass |
| `--test all -- --ignored infer_inside infer_assumption fold_field_census::` (the whole grids, the corpus, and the census) | 3 passed |
| **On `4bec6a0f`, before the clean-up and the last tests** | |
| `cargo test -p borzoi` | 1,262 and 823 passed, and the smaller groups |
| `corpus-sweeps.sh` for `lsp-parser-corpus`, `path-equal-buffers`, `xml-doc-shipped`, `xml-doc-source`, `inheritdoc` | pass |
| `corpus-sweeps.sh` for `resolve-corpus`, `attr-resolution`, `silent-region`, `auto-open-member` | pass |

Failures and stops on the way:

- An earlier run of all of `--test all` had 5 failures in `infer_annotation_entity_diff`. Two test
  processes were building `fcs-dump` in the same checkout at the same time. Alone, all 6 pass.
- One run of `--test all` was killed because the machine ran out of memory. I had too much running at
  once. No test had failed, and the next run passed.
- Two long runs hit the two-hour limit of my tool while the mutations were also running. I ran
  their unfinished parts again.

## Not checked

- `project-corpus-gate.sh`. I ran no `codex` review, as the brief asks.
- The LSP tests and sweeps, and the four resolver sweeps, on the final commit. They ran on
  `4bec6a0f`, which differs from it by the clean-up, the new tests and the rebase.
- `infer-corpus-diff`, the whole grids and the census on the final commit. The last rebase brought in
  three commits, which change only tests and test helpers.
- The mutations ran against the three test files of this change and one incremental test, not
  against the whole suite.

## What to look at

- `Gen::walk_inside` and `Gen::walk_expression` in `infer/inside.rs`, where the two inferences differ.
- `Gen::differs`. If something set it too rarely, we would skip a second inference that matters.
  `InferenceRuns::Both` tests that.
- `may_drop_chain`, which holds the exception that needs your decision.
- `is_checked_past` in `infer/syntax.rs`, the list of patterns that we know F# accepts.
