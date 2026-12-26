# Report for 2081c: nothing is published from inside a form FCS may not check

Commit: `f01ff20a67343a656b3258422c6c20090ba7f37a` on `claude/undecided-forms-2081c`, one commit on `main` at `f73b2e6e`.
Fixes #2081. **It stands on `main` alone and goes first.** 2081b goes on top, then 2084a.

## Can it stand alone

Yes. What it needed from 2081b was a record, on a type variable, that the variable is not
free. That record now comes in here, for the two kinds it uses: a subtype of a known type, and
a conversion's operand. 2081b adds a third kind, for a variable the function declares, and
the rule that nothing fixes one.

Two groups of cells wait for the changes above, and are wrong on `main` as they are here:

- for 2084a: a case applied to the wrong number of fields, or to a field given by name;
- for 2081b: a form met with a type variable its function declares.

## What was wrong

FCS relates a few forms to the type expected of them before it checks their parts. Where that
fails it reports the form and checks nothing inside. Inference walked the inside anyway. With
`type D = A of int | B`:

    let k = [ 1 ]
    if b then 1 else A ("s".Length)

`main` publishes `String.Length` for the second line. FCS never looks it up.

## The claim

`Gen::inside` (`infer/inside.rs`) names five forms: a lambda, a tuple, an `if` without `else`
or a `while` (both need `unit`), a union case applied to one argument, and an `exception`
constructor so applied. Where the expected type is not known to be what the form needs, the
prefix ends and nothing inside is recorded.

The same holds for what a pattern guards, where FCS drops the whole lambda, `let` or function:
a type test, or a pattern whose parts disagree on a type.

`form` lists every kind of expression by name, with no `_`, so a new one doesn't compile until
someone decides it.

## Every `true`, and what it rests on

| Form | Fits when | What else FCS asks first |
|---|---|---|
| Any but a lambda | nothing is expected | nothing |
| Tuple | a free variable | `equality` and `comparison` pass to the elements. A marked variable is unknown |
| | a known tuple of any length | nothing. The elements are checked either way |
| `if` without `else`, `while` | a free variable with no constraint, or `unit` | nothing |
| Case | a free variable with no constraint, or its own union at any arguments | field count and names, left to 2084a |
| Exception | a free variable with no constraint | the same. Its type is not modelled, so no known type fits |
| Lambda | nothing expected, or a free variable with no constraint that no earlier parameter fixed | its patterns, always |
| | a function type whose domains fit its patterns, and whose rest fits the rest | the same |
| A lambda's pattern | a name or `_`; `()` for `unit`; an annotation that is exactly the domain; a tuple, by element; a free variable not fixed before | |

A variable is free only while the prefix is whole, and only if it has neither mark. No
variable carries another kind of constraint unseen, because a use of anything declared with
one is not typed. The exception is a declared variable, as above.

## Against `main`

**Nothing goes to wrong, from right or from nothing, in any set, in rejected programs too.**

| | 35 sets with nested cases | 39 others: the sets without them, and the grid of 2084a |
|---|---|---|
| Answers on `main` | 413,228 | 1,021,661 |
| Right, now wrong | 0 | 0 |
| Nothing, now wrong | 0 | 0 |
| Wrong, now nothing | 2142 binders, 1647 types, 9748 members, 11001 receivers | 3515 binders, 2964 types, 11515 members, 14114 receivers |
| Right, now nothing | 7640 binders, 4921 types, 7078 members, 7671 receivers | 13813 binders, 13235 types, 11740 members, 12993 receivers |

In the nested sets FCS accepts 2655 of the functions that lose an answer. The sets were made
to hold these forms, so they lose far more than real code does.

## What the corpus loses

| | `main` | now |
|---|---|---|
| Each file alone | 25426 | 25328 |
| By directory | 20283 | 20236 |

Each is a member or a receiver. No type and no binder is lost, and nothing is gained.

**F# has 96 of the 98, and all 47.** I asked FCS for the uses in each file, alone. The two it
lacks are `MethodCalls.fs:2183`: without the rest of the project it doesn't know the type the
lambda is passed to, and never checks the lambda. So those two were wrong.

"Inside a" is the form that has to be let through to win the answer back. "Other" is none of
the three on its own.

| Where | What | Kinds | F# has it | Inside a |
|---|---|---|---|---|
| `buildtools/fsyacc/fsyaccdriver.fs:180` | `input`, `output` | 2 alone, 2 by directory | yes | tuple |
| `src/Compiler/AbstractIL/il.fs:3554` | `TypeRef` | 1 alone, 1 by directory | yes | tuple |
| `src/Compiler/AbstractIL/il.fs:4605` | `CallingConv`, `Name`, `GenericParams`, `ParameterTypes`, `Return` | 5 alone, 5 by directory | yes | tuple |
| `src/Compiler/AbstractIL/il.fs:4608` | `Name`, `FieldType` | 2 alone, 2 by directory | yes | tuple |
| `src/Compiler/AbstractIL/il.fs:4614` | `Name`, `FieldType` | 2 alone, 2 by directory | yes | tuple |
| `src/Compiler/AbstractIL/il.fs:4829` | `typ_Object` | 1 alone, 1 by directory | yes | tuple |
| `src/Compiler/AbstractIL/il.fs:6223` | `Name` | 1 alone, 1 by directory | yes | other |
| `src/Compiler/AbstractIL/ilreflect.fs:1734` | `IsInterface` | 2 alone, 0 by directory | yes | other |
| `src/Compiler/AbstractIL/ilreflect.fs:1620` | `DefineLabelAndLog` | 1 alone, 0 by directory | yes | other |
| `src/Compiler/AbstractIL/ilwrite.fs:3352` | `Length` | 1 alone, 0 by directory | yes | other |
| `src/Compiler/AbstractIL/ilwrite.fs:3355` | `Length` | 1 alone, 0 by directory | yes | other |
| `src/Compiler/AbstractIL/ilwrite.fs:3361` | `Length` | 1 alone, 0 by directory | yes | other |
| `src/Compiler/AbstractIL/ilwrite.fs:4623` | `dumpDebugInfo` | 1 alone, 0 by directory | yes | tuple |
| `src/Compiler/AbstractIL/ilwrite.fs:4624` | `embeddedPDB` | 1 alone, 0 by directory | yes | tuple |
| `src/Compiler/AbstractIL/ilwrite.fs:4625` | `pdbfile` | 1 alone, 0 by directory | yes | tuple |
| `src/Compiler/AbstractIL/ilwrite.fs:4626` | `outfile` | 1 alone, 0 by directory | yes | tuple |
| `src/Compiler/AbstractIL/ilwrite.fs:4629` | `signer` | 1 alone, 0 by directory | yes | tuple |
| `src/Compiler/AbstractIL/ilwrite.fs:4630` | `deterministic` | 1 alone, 0 by directory | yes | tuple |
| `src/Compiler/AbstractIL/ilwrite.fs:4631` | `pathMap` | 1 alone, 0 by directory | yes | tuple |
| `src/Compiler/Checking/MethodCalls.fs:2183` | `ToString` | 2 alone, 0 by directory | **no** | lambda |
| `src/Compiler/Checking/NameResolution.fs:3300` | `amap` | 1 alone, 0 by directory | yes | case |
| `src/Compiler/Checking/NameResolution.fs:4631` | `amap` | 1 alone, 0 by directory | yes | case |
| `src/Compiler/Checking/NameResolution.fs:4778` | `g` | 1 alone, 0 by directory | yes | lambda |
| `src/Compiler/Checking/NameResolution.fs:4779` | `amap` | 1 alone, 0 by directory | yes | lambda |
| `src/Compiler/Checking/NameResolution.fs:4782` | `InfoReader` | 1 alone, 0 by directory | yes | lambda |
| `src/Compiler/Checking/NameResolution.fs:4797` | `InfoReader` | 1 alone, 0 by directory | yes | lambda |
| `src/Compiler/Checking/NameResolution.fs:4812` | `InfoReader` | 1 alone, 0 by directory | yes | lambda |
| `src/Compiler/Checking/NameResolution.fs:4820` | `InfoReader` | 1 alone, 0 by directory | yes | lambda |
| `src/Compiler/Checking/NameResolution.fs:4825` | `InfoReader` | 1 alone, 0 by directory | yes | lambda |
| `src/Compiler/Checking/NameResolution.fs:4918` | `InfoReader` | 1 alone, 0 by directory | yes | lambda |
| `src/Compiler/Checking/OverloadResolutionRules.fs:454` | `g` | 0 alone, 1 by directory | yes | lambda |
| `src/Compiler/Checking/infos.fs:2692` | `SetterMethod` | 1 alone, 0 by directory | yes | tuple |
| `src/Compiler/Checking/infos.fs:2694` | `GetterMethod` | 1 alone, 0 by directory | yes | tuple |
| `src/Compiler/Service/ServiceAssemblyContent.fs:147` | `TopRequiresQualifiedAccess`, `FixParentModuleSuffix` | 2 alone, 0 by directory | yes | other |
| `src/Compiler/Service/ServiceXmlDocParser.fs:222` | `Length` | 2 alone, 0 by directory | yes | tuple |
| `src/Compiler/Service/ServiceXmlDocParser.fs:241` | `TrimEnd` | 1 alone, 0 by directory | yes | tuple |
| `src/Compiler/SyntaxTree/UnicodeLexing.fs:45` | `Read` | 2 alone, 2 by directory | yes | other |
| `src/Compiler/TypedTree/GeneratedNames.fs:71` | `Substring` | 2 alone, 2 by directory | yes | tuple |
| `src/FSharp.Core/array.fs:1034` | `Length` | 1 alone, 0 by directory | yes | other |
| `src/FSharp.Core/printf.fs:1451` | `WriteLine` | 2 alone, 0 by directory | yes | lambda |
| `tests/FSharp.Compiler.ComponentTests/CompilerService/EncMethodDebugInformationTests.fs:679` | `Clear` | 1 alone, 1 by directory | yes | lambda |
| `tests/FSharp.Compiler.ComponentTests/Conformance/PatternMatching/Named/activePatterns07.fs:23` | `Length` | 2 alone, 2 by directory | yes | other |
| `tests/FSharp.Compiler.ComponentTests/EmittedIL/Structure/CodeGenHelper.fs:150` | `Name` | 2 alone, 2 by directory | yes | other |
| `tests/FSharp.Compiler.ComponentTests/Language/RuntimeAsync/RuntimeAsyncReraiseOwnership.fs:161` | `FromSeconds` | 1 alone, 1 by directory | yes | lambda |
| `tests/FSharp.Compiler.Service.Tests/DeltaMetadata/FSharpDeltaMetadataWriterTests.fs:127` | `ReadByte` | 2 alone, 2 by directory | yes | other |
| `tests/FSharp.Compiler.Service.Tests/DeltaMetadata/MetadataDeltaTestHelpers.fs:1830` | `ReadByte` | 2 alone, 2 by directory | yes | other |
| `tests/FSharp.Compiler.Service.Tests/DeltaMetadata/MetadataDeltaTestHelpers.fs:1836` | `ReadByte` | 2 alone, 2 by directory | yes | other |
| `tests/FSharp.Compiler.Service.Tests/EditorServiceAsserts.fs:491` | `Length` | 1 alone, 1 by directory | yes | other |
| `tests/FSharp.Test.Utilities/CompilerAssert.fs:533` | `Replace` | 1 alone, 1 by directory | yes | other |
| `tests/FSharp.Test.Utilities/CompilerAssert.fs:534` | `Replace` | 1 alone, 1 by directory | yes | other |
| `tests/FSharp.Test.Utilities/ProjectGeneration.fs:169` | `Version` | 1 alone, 0 by directory | yes | other |
| `tests/fsharp/regression/4715/date.fs:12` | `Date` | 2 alone, 2 by directory | yes | case |
| `tests/fsharp/tests.fs:2104` | `FileMajorPart`, `FileMinorPart`, `FileBuildPart`, `FilePrivatePart` | 8 alone, 0 by directory | yes | tuple |
| `tests/fsharp/tests.fs:2108` | `ProductMajorPart`, `ProductMinorPart`, `ProductBuildPart`, `ProductPrivatePart` | 8 alone, 0 by directory | yes | tuple |
| `vsintegration/tests/FSharp.Editor.Tests/Helpers/ProjectOptionsBuilder.fs:73` | `Delete` | 1 alone, 1 by directory | yes | other |
| `vsintegration/tests/FSharp.Editor.Tests/Helpers/RoslynHelpers.fs:38` | `Exists` | 1 alone, 1 by directory | yes | lambda |
| `vsintegration/tests/FSharp.Editor.Tests/Helpers/RoslynHelpers.fs:43` | `LoadFrom` | 1 alone, 1 by directory | yes | lambda |
| `vsintegration/tests/FSharp.Editor.Tests/QuickInfoTests.fs:24` | `Substring` | 2 alone, 2 by directory | yes | other |
| `vsintegration/tests/FSharp.Editor.Tests/QuickInfoTests.fs:25` | `Substring`, `Length` | 4 alone, 4 by directory | yes | other |
| `vsintegration/tests/Salsa/VsMocks.fs:888` | `GetIUnknownForObject` | 1 alone, 1 by directory | yes | tuple |
| `vsintegration/tests/Salsa/VsMocks.fs:893` | `GetIUnknownForObject` | 1 alone, 1 by directory | yes | tuple |

### The one shape worth winning back

**A tuple written as a function's argument, or left of `|>`: 45 of the 98.** Lambdas are worth
16 and cases 4. FCS lets an argument convert, so it checks a tuple's elements there whatever
type is expected.

I tried the rule outside this change, against the whole grids.

| Rule | Wins back | Grid failures |
|---|---|---|
| Any tuple met with an unknown type | 45 | 248 |
| Only one written as an argument | 45 | 32 |
| And not where the type is marked as a conversion's | 45 | 16 |

The failures I read of the last 16 are one shape: `byte (both (1, "s".Length) ...)` after the
prefix has ended. The conversion's constraint reaches the tuple in FCS, and inference has lost
the link. **So the rule is not yet shown to be sound.** It would also need to rule out a tuple
anywhere inside a conversion's operand, which I didn't try. It is not in this change.

## The tests

`infer_inside_diff` is graded on every type, binder, member and receiver, and none is wrong.

| Grid | Whole | In the ordinary suite |
|---|---|---|
| Forms by place | 8616 | 2872 |
| Lambdas by parameters | 3960 | 1044 |
| Patterns that guard | 840 | 420 |
| What encloses a form | 4452 | 371 |

The ordinary suite runs a part in which any two settings that meet still do (`covering`, in
`oracle-harness`), and the `infer-corpus-diff` sweep the whole. Both use the same
expectations. In two of the grids some settings are kept together as one, because a mutation
there needs three to meet. These tests and `infer_class_lookups` took 42 s, with another job
running on the same four cores. I have not timed them on a quiet machine, against the 30 s
you asked for.

`infer_class_lookups` counts how often the unification table is asked, for a source and one
eight times longer. The expected type is looked at only at its outermost, so many forms that
meet one wide type cost no more than the plain expressions beside them.

## Mutations

On the tests of the ordinary suite. The numbers are failures in each test that caught it.

| Mutation | Result |
|---|---|
| Every form taken as checked (`main`) | caught by 2 tests, 10 and 1196 |
| Receivers recorded while muted | caught by 2 tests, 1 and 629 |
| Member resolutions recorded while muted | caught by 2 tests, 1 and 629 |
| Local binders recorded while muted | caught by 1 test, 1 |
| Nodes recorded while muted | caught by 1 test, 5 |
| The prefix not ended | caught by 1 test, 10 |
| Lambdas not named | caught by 2 tests, 5 and 556 |
| Tuples not named | caught by 2 tests, 4 and 44 |
| An `if` without `else` not named | caught by 1 test, 34 |
| `while` not named | caught by 1 test, 52 |
| Cases not named | caught by 2 tests, 3 and 328 |
| Exceptions not named | caught by 1 test, 64 |
| An exception fits a known type | caught by 1 test, 22 |
| A constraint on a variable not asked, of a case, an exception or `unit` | caught by 1 test, 12 |
| A constraint on a variable not asked, of a lambda | caught by 1 test, 10 |
| A lambda's result fixed by a parameter still free | caught by 1 test, 12 |
| A constraint on a parameter's domain not asked | caught by 1 test, 12 |
| A shared variable fixed twice | caught by 1 test, 6 |
| A marked class free | caught by 1 test, 4 |
| A variable free after the prefix ends | caught by 1 test, 30 |
| A variable free though FCS may know it | caught by 2 tests, 10 and 6 |
| A tuple fits any known type | caught by 1 test, 18 |
| A case fits any union | caught by 1 test, 6 |
| A case fits only a free type | caught by 1 test, 3 |
| A failed case against another type walked | caught by 2 tests, 10 and 1196 |
| A lambda's parameters not compared with its domain | caught by 1 test, 184 |
| An annotation fits any type | caught by 1 test, 86 |
| A structured pattern not compared after the prefix ends | caught by 1 test, 52 |
| A conversion's operand not marked | caught by 1 test, 4 |
| A lambda's patterns not asked | caught by 1 test, 114 |
| A `let`'s patterns not asked | caught by 1 test, 128 |
| A function's patterns not asked | caught by 1 test, 102 |
| A type test passed | caught by 1 test, 54 |
| Conjunctions passed | caught by 1 test, 58 |
| Alternatives passed | caught by 1 test, 20 |
| List elements may differ | caught by 1 test, 56 |
| Both sides of `::` may differ | caught by 1 test, 20 |
| Both sides of `as` may differ | caught by 1 test, 40 |
| No pattern passed | caught by 1 test, 2 |
| The whole expected type resolved for every expression (review 3) | caught by 1 test |
| The whole expected type resolved for a form (review 3) | caught by 1 test |

The first one about "a case, an exception or `unit`" survived at first. The place grid now keeps
the form together with whether the prefix is whole, and catches it.

## Manifests

118 lines of `infer_corpus_dump.txt` move, and one of `infer_check_order_pins.txt`. No line
gains an answer. They are the losses above, and reasons for ending early.

## Commands

Those marked (1) ran on `0bdb48b7`, which differs from the pushed commit in the settings of one
grid of `infer_inside_diff.rs` and nothing else. The others are on the pushed commit.

| Command | Result |
|---|---|
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| `cargo test -p borzoi-sema --test all -- infer_inside infer_class_lookups all_case_groups` | 6 passed |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | clean (1) |
| `cargo doc` with `-D warnings`: `borzoi-sema` with all features and with none, and `borzoi-oracle-harness` | clean (1) |
| `cargo test -p borzoi-sema --lib` | 370 passed (1) |
| `cargo test -p borzoi-oracle-harness` | passed (1) |
| `cargo test -p borzoi-sema --test all -- infer_ named_argument resolve_named all_case_groups` | 441 passed (1) |
| `corpus-sweeps.sh sema`, all 8 steps, the whole grids among them | passed (1) |
| `cargo test -p borzoi` | 1192 unit and 784 integration tests passed, and the 4 in its other targets (1) |
| `corpus-sweeps.sh lsp` | all 5 steps passed (1) |

## Not checked

- The groups of `--test all` not named above.
- The newest `main`. Eight commits landed during these checks, one of them in the resolver
  (`3f2be33e`). This merges with them without a conflict.
- `project-corpus-gate.sh`. I ran no `codex` review, as the brief asks.

## Still wrong, on `main` too

- What waits for 2081b and 2084a, above.
- `let f p : obj = A (mono p)`, valid, gets `'a -> obj` for `bool -> obj`. 2084a closes this.
- `q.Foo("s".Length)` with `q` of unknown type (#2139).
- Code FCS checks and keeps no node of: the body of `fun (()) -> e`, and code around a `match`
  whose pattern FCS doesn't get past. As far as I know this isn't filed.
