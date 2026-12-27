# Report for 2081c: nothing is published from inside a form FCS may not check

Commit: `8165cb9511161e07cf27a2668b6fbf2fb541dadd` on `claude/undecided-forms-2081c`, one commit on `main` at `c914fea7`.
It is `ba43558e` with round 3's three findings fixed. Fixes part of #2081.
**It stands on `main` alone and goes first.** 2081b goes on top, then 2084a.

## Round 3

**1. The declined function: fixed, by giving it no type at all.** I reproduced it. Where FCS may
drop a function for a parameter's pattern, the function is now withheld, as `main` withholds
one whose declared type variables may not hold: it is not published, and a use of it is not
typed and has its arguments not walked. You asked for what `main` does to the function first,
and for this if that needed more. It does: with `: int` on a function that FCS drops,
`main` gives its later uses `int`, where FCS has `obj`. This change was silent there, and doing
as `main` does would bring that back.

**It costs nothing on the corpus.** The dump is the same to the line, 80 lost with each file
alone and 30 by directory. It does cost valid programs: a use of a function with a parameter
such as `[ (y: int) ]`, which is legal, has nothing published in its arguments.

The other places where this change stops before `main` does, and what `main` recorded after
them that something later reads:

| Place | What `main` goes on to record | Does something later read it |
|---|---|---|
| `unannotated_binding`, a function | its type, its declared variables, that it is withheld | its uses did. Now withheld |
| `annotated_function_binding` | the same, with its annotated result | the same |
| the same two | its parameters' types | nothing: only its body names them. `main` publishes an annotated one, and this does not, as before round 3 |
| `infer_let_in`, a `let` whose pattern FCS may drop it for | its locals | nothing: only its own body names them |
| the same | that outer variables its body touches may be fixed there | nothing. It is read by decisions and equalities, and once the prefix has ended (it ends here) no decision is taken, and an equality binds only variables it has just made |
| the same | its own type | what is around it, which is given none and is related to nothing |
| `apply`, a case whose relation fails | nothing new: `main` stops there too | |

`walk_inside` does not stop: it walks as `main` does and records no answer. A muted local is
still noted as one, so it stays unpublished.

**Why the sets missed it.** None used a declined function afterwards. Every set now has, after
each function, a call of it with an overloaded method in an argument, and a function that pairs
it with its own parameter; and after each `let` of a name on one line, a use of that name and of
the function's first plain parameter. There is one new set, of 11,088 programs, for this
shape: type variables declared or not, the parameter's pattern, the annotation and the use.

**2. The second walk: fixed.** `inside` no longer asks. Where a case meets a type known not to be
its union, its own relation is what says: it fails and the fields are not walked, or it is not
taken and they are walked muted. With 320 elements and 320 arms of `One 1`, that is 323,786
lookups, and 329,564 for `one 1`. The scaling test has four more pairs, in which every type is
known and the prefix goes on to the end, one of them with arms whose type fits.

**3. The count: fixed.** It takes only answers in the generated programs.

The tests have a new grid, `used`, for finding 1. Without the withholding, 34 programs of its
ordinary part fail.

## Round 2: the newly known types are gone

All three findings were real, and I reproduced the first two. Round 1's fix passed on a known
type in places where inference had none before. That gave what is inside types it did not
have, and there #2139 and #2230 are open.

**The corpus loss is the same without them: 80 with each file alone, and 30 by directory**, the
same answers to the line. So those types won back nothing there.

| Child | What F# checks it against | On `main` | Now |
|---|---|---|---|
| A loop's body | a new type | unknown | new |
| The left of `;` | a new type | unknown once the prefix ended | new |
| The elements of a tuple, and a lambda's body, met with a new type | new types | unknown once the prefix ended | new |
| The elements of a tuple met with a type that isn't a tuple, or one of another length | new types | unknown once the prefix ended | new |
| An argument of a call with several overloads | a new type | unknown once the prefix ended | new |

"Unknown" is what this change would make of the types `main` passes there, as it reads an
expected type where `main` does not. A lambda's body behind a tuple or a case is a use of the
third row: it gets a new type where the lambda itself is met with one, and otherwise nothing.

**Dropped, and what #2139 and #2230 would win back once they are fixed:**

| Child | What F# checks it against |
|---|---|
| The right of `let (p: T) = ...`, or of any pattern with an annotation | the pattern's type |
| A `match` clause after one that isn't typed | the `match`'s expected type, if it has one |
| A lambda's body behind a tuple or a case, where the lambda's type is known | the rest of that type |
| The branch of an `if` with no `else`, once the prefix has ended | `unit` |

`after_parameters` is gone, and the third finding with it.

**The property, as a check in the code.** A known type can only be passed on together with the
place it is passed on at, a `KnownAt`. Its variants are the places there are, and all of them
are places where `main` passes one. A new one needs a new variant, beside a comment that names
the two issues and the places left out on purpose. The compiler checks that a place is named.
It does not check that the list is right.

**The property, measured.** The figures here are round 2's, and round 3 showed what those sets
lacked. The new ones are under "Against `main`". Over 77 sets, 1,435,163 answers on `main`, there
was no answer that this published and `main` did not. The "nothing on `main`, now right" of round 1, 4 and 2, all came from the types that
are gone. I also ran the sets with the fresh types switched off at their source: that too has
none, and loses more. So `Fresh` only keeps answers that `main` has.

| | With `Fresh` | Without |
|---|---|---|
| Nothing on `main`, now published | 0 | 0 |
| Right on `main`, now nothing | 77,872 | 79,146 |

The review's two programs are in the tests, with two like them.

These stay unknown, as F# itself or inference can't say:

| Child | Why |
|---|---|
| An operand of `+`, `<` and the like | F# shares its type with the other operand and the result, under a constraint |
| A conversion's operand | a new type, but under a constraint |
| An argument of a call that isn't decided | F# may not come to it (#2139) |
| An argument of a method whose parameter's type inference can't read | F# knows it, inference doesn't |
| An argument met with a function's type variable, once the prefix ended | the result is related first, and may have fixed it |
| Whatever is inside something met with an unknown type | |

And these are not walked at all, here or on `main`: a condition or a guard that is more than a
name or a literal, and all of a `for`, a `try ... with` and a `try ... finally`.

## Round 1's other findings

**1.** was the one above.

**2. The must-publish check: fixed.** It asks for the member and the receiver at each access
that was put in, by its place.

**3. Overloads: fixed.** A member is compared by its documentation comment ID, such as
`M:System.String.PadLeft(System.Int32)`. I took F#'s from the `uses` dump, not from
`overloads`. It has the ID at every use, also where F# rejects the call. The two agree on all
200 valid calls I tried, 50 methods in 4 places each. `overloads` fails outright on a file
with some rejected calls.

It found one kind of wrong overload, **on `main` too, and not fixed here**:

| Program, all rejected | F#'s use | Ours |
|---|---|---|
| `if b then 1 else "s".PadLeft(3, 'c')` | `PadLeft(int)` | `PadLeft(int, char)` |
| `if b then 1 else "s".Substring(1, 2)` | `Substring(int)` | `Substring(int, int)` |
| `let f (b: bool) : int = "s".PadLeft(3, 'c')` | `PadLeft(int)` | `PadLeft(int, char)` |
| `1 + "s".PadLeft(3, 'c')` | `PadLeft(int)` | `PadLeft(int, char)` |

F# relates the call's result first. That fails, so it never chooses an overload, and its use
names the first there is. Ours is the only one that takes two arguments. The grid of
enclosures leaves out that one pair of settings, by name. None of the 74 sets below holds such
a call, here or on `main`.

**4. The quadratic scan: fixed.** The list is a set. `infer_class_lookups` has a source for a
wide lambda, 7.3 times the lookups for 8 times the width. That test counts lookups in the
unification table, so it would not see a scan of a list. The set is what rules that out.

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
| Any but a lambda | nothing is expected, or a type F# has just made | nothing |
| Tuple | a free variable | `equality` and `comparison` pass to the elements. A marked variable is unknown |
| | a known tuple of any length | nothing. The elements are checked either way |
| `if` without `else`, `while` | a free variable with no constraint, or `unit` | nothing |
| Case | a free variable with no constraint, or its own union at any arguments | field count and names, left to 2084a |
| Exception | a free variable with no constraint | the same. Its type is not modelled, so no known type fits |
| Lambda | nothing expected, a type F# has just made, or a free variable with no constraint that no earlier parameter fixed | its patterns, always |
| | a function type whose domains fit its patterns, and whose rest fits the rest | the same |
| A lambda's pattern | a name or `_`; `()` for `unit`; an annotation that is exactly the domain; a tuple, by element; a free variable not fixed before | |

A variable is free only while the prefix is whole, and only if it has neither mark. No
variable carries another kind of constraint unseen, because a use of anything declared with
one is not typed. The exception is a declared variable, as above.

## Against `main`

**Nothing goes to wrong, from right or from nothing, in any set, in rejected programs too.**

| | 35 sets with nested cases | 44 others |
|---|---|---|
| Answers on `main` | 1,362,150 | 3,856,001 |
| Right, now wrong | 0 | 0 |
| Nothing, now wrong | 0 | 0 |
| Nothing, now right | 0 | 0 |
| Wrong, now nothing | 4433 binders, 3853 types, 9274 members, 10361 receivers | 9578 binders, 8436 types, 12542 members, 13791 receivers |
| Right, now nothing | 18143 binders, 14675 types, 6555 members, 7271 receivers | 45057 binders, 38905 types, 13092 members, 15646 receivers |

Every set has the later uses described above. The others are the sets without nested cases, the
grid of 2084a, a few programs from the reviews, and the new set for round 3. `main` here is
`9f8a24ae`; nothing in sema changed between it and `c914fea7`. Overloads are told apart
on both sides. In the nested sets FCS accepts 5418 of the functions that lose an answer. The
sets were made to hold these forms, so they lose far more than real code does.

## What the corpus loses

| | `main` | now |
|---|---|---|
| Each file alone | 25426 | 25346 |
| By directory | 20283 | 20253 |

Each is a member or a receiver. No type and no binder is lost, and nothing is gained.

**F# has 78 of the 80, and all 30.** I asked FCS for the uses in each file, alone. The two it
lacks are `MethodCalls.fs:2183`: without the rest of the project it doesn't know the type the
lambda is passed to, and never checks the lambda. So those two were wrong.

"Inside a" is the form that has to be let through to win the answer back. "Other" is none of
the three on its own.

| Where | What | Answers | F# has it | Inside a |
|---|---|---|---|---|
| `buildtools/fsyacc/fsyaccdriver.fs:180` | `input`, `output` | 2 alone, 2 by directory | yes | tuple |
| `src/Compiler/AbstractIL/il.fs:3554` | `TypeRef` | 1 alone, 1 by directory | yes | tuple |
| `src/Compiler/AbstractIL/il.fs:4605` | `CallingConv`, `Name`, `GenericParams`, `ParameterTypes`, `Return` | 5 alone, 5 by directory | yes | tuple |
| `src/Compiler/AbstractIL/il.fs:4608` | `Name`, `FieldType` | 2 alone, 2 by directory | yes | tuple |
| `src/Compiler/AbstractIL/il.fs:4614` | `Name`, `FieldType` | 2 alone, 2 by directory | yes | tuple |
| `src/Compiler/AbstractIL/il.fs:4829` | `typ_Object` | 1 alone, 1 by directory | yes | tuple |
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
| `src/FSharp.Core/printf.fs:1451` | `WriteLine` | 2 alone, 0 by directory | yes | lambda |
| `tests/FSharp.Compiler.ComponentTests/CompilerService/EncMethodDebugInformationTests.fs:679` | `Clear` | 1 alone, 1 by directory | yes | lambda |
| `tests/FSharp.Compiler.ComponentTests/Conformance/PatternMatching/Named/activePatterns07.fs:23` | `Length` | 2 alone, 2 by directory | yes | other |
| `tests/FSharp.Compiler.ComponentTests/Language/RuntimeAsync/RuntimeAsyncReraiseOwnership.fs:161` | `FromSeconds` | 1 alone, 1 by directory | yes | lambda |
| `tests/FSharp.Test.Utilities/CompilerAssert.fs:533` | `Replace` | 1 alone, 1 by directory | yes | other |
| `tests/FSharp.Test.Utilities/CompilerAssert.fs:534` | `Replace` | 1 alone, 1 by directory | yes | other |
| `tests/FSharp.Test.Utilities/ProjectGeneration.fs:169` | `Version` | 1 alone, 0 by directory | yes | other |
| `tests/fsharp/regression/4715/date.fs:12` | `Date` | 2 alone, 2 by directory | yes | case |
| `tests/fsharp/tests.fs:2104` | `FileMajorPart`, `FileMinorPart`, `FileBuildPart`, `FilePrivatePart` | 8 alone, 0 by directory | yes | tuple |
| `tests/fsharp/tests.fs:2108` | `ProductMajorPart`, `ProductMinorPart`, `ProductBuildPart`, `ProductPrivatePart` | 8 alone, 0 by directory | yes | tuple |
| `vsintegration/tests/FSharp.Editor.Tests/Helpers/RoslynHelpers.fs:38` | `Exists` | 1 alone, 1 by directory | yes | lambda |
| `vsintegration/tests/FSharp.Editor.Tests/Helpers/RoslynHelpers.fs:43` | `LoadFrom` | 1 alone, 1 by directory | yes | lambda |
| `vsintegration/tests/Salsa/VsMocks.fs:888` | `GetIUnknownForObject` | 1 alone, 1 by directory | yes | tuple |
| `vsintegration/tests/Salsa/VsMocks.fs:893` | `GetIUnknownForObject` | 1 alone, 1 by directory | yes | tuple |

### The one shape worth winning back

**A tuple written as a function's argument, or left of `|>`: 45 of the 80.** Lambdas are worth
16 and cases 4. FCS lets an argument convert, so it checks a tuple's elements there whatever
type is expected.

I tried the rule outside this change, against the whole grids as they were in round 1.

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
| Forms by place | 11760 | 3920 |
| Lambdas by parameters | 3960 | 1044 |
| Patterns that guard | 840 | 420 |
| A function used after it is declined | 13656 | 569 |
| What encloses a form | 4428 | 371 |

The ordinary suite runs a part in which any two settings that meet still do (`covering`, in
`oracle-harness`), and the `infer-corpus-diff` sweep the whole. Both use the same
expectations. In two of the grids some settings are kept together as one, because a mutation
there needs three to meet. The ordinary part takes 20 s
on four cores, with my other work paused, under the 30 s you asked for.

`infer_class_lookups` counts how often the unification table is asked, for a source and one
eight times longer. The expected type is looked at only at its outermost, so many forms that
meet one wide type cost no more than the plain expressions beside them.

## Mutations

On the tests of the ordinary suite. The numbers are failures in each test that caught it.

| Mutation | Result |
|---|---|
| Every form taken as checked (`main`) | caught by 2 tests, 10 and 2784 |
| Receivers recorded while muted | caught by 2 tests, 1 and 1526 |
| Member resolutions recorded while muted | caught by 2 tests, 1 and 1526 |
| Local binders recorded while muted | caught by 1 test, 1 |
| Nodes recorded while muted | caught by 1 test, 5 |
| The prefix not ended | caught by 1 test, 10 |
| Lambdas not named | caught by 2 tests, 5 and 1304 |
| Tuples not named | caught by 2 tests, 4 and 152 |
| An `if` without `else` not named | caught by 1 test, 82 |
| `while` not named | caught by 1 test, 118 |
| Cases not named | caught by 2 tests, 3 and 540 |
| Exceptions not named | caught by 1 test, 154 |
| An exception fits a known type | caught by 1 test, 60 |
| A constraint on a variable not asked, of a case, an exception or `unit` | caught by 1 test, 12 |
| A constraint on a variable not asked, of a lambda | caught by 1 test, 144 |
| A lambda's result fixed by a parameter still free | caught by 1 test, 12 |
| A constraint on a parameter's domain not asked | caught by 1 test, 12 |
| A shared variable fixed twice | caught by 1 test, 6 |
| A marked class free | caught by 1 test, 78 |
| A variable free after the prefix ends | caught by 1 test, 14 |
| A variable free though FCS may know it | caught by 2 tests, 10 and 126 |
| A tuple fits any known type | caught by 1 test, 56 |
| A case fits any union | caught by 1 test, 6 |
| A case fits only a free type | caught by 1 test, 3 |
| A failed case against another type walked | caught by 2 tests, 10 and 2784 |
| A lambda's parameters not compared with its domain | caught by 1 test, 402 |
| An annotation fits any type | caught by 1 test, 148 |
| A structured pattern not compared after the prefix ends | caught by 1 test, 58 |
| A conversion's operand not marked | caught by 1 test, 60 |
| A lambda's patterns not asked | caught by 1 test, 114 |
| A `let`'s patterns not asked | caught by 1 test, 128 |
| A function's patterns not asked | caught by 1 test, 102 |
| A type test passed | caught by 1 test, 54 |
| Conjunctions passed | caught by 1 test, 58 |
| Alternatives passed | caught by 1 test, 20 |
| List elements may differ | caught by 1 test, 56 |
| Both sides of `::` may differ | caught by 1 test, 20 |
| Both sides of `as` may differ | caught by 1 test, 40 |
| No pattern passed | caught by 1 test, 16 |
| The whole expected type resolved for every expression (review 3) | caught by 1 test |
| The whole expected type resolved for a form (review 3) | caught by 1 test |
| A loop's body unknown | caught by 1 test, 90 |
| A new type split into unknown elements | caught by 1 test, 20 |
| The elements of a tuple related at its end not known to be new | caught by 1 test, 1 |
| An overloaded call's argument not known to be new | caught by 1 test, 11 |
| A statement's type not known to be new | caught by 2 tests, 1 and 161 |
| A new type split into an unknown result | caught by 1 test, 9 |
| The body behind a tuple parameter, met with a new type, unknown | caught by 1 test, 1 |
| An `else` met as if nothing had fixed its type | caught by 2 tests, 6 and 304 |
| A later clause met as if nothing had fixed its type | caught by 1 test, 40 |
| An annotated pattern's type passed on (round 2) | caught by 1 test, 2 |
| The `match`'s type passed on after an untyped clause (round 2) | caught by 1 test, 2 |
| A function whose parameters may be rejected not withheld (round 3) | caught by 1 test, 34 |
| A case whose relation is not taken: its fields as if checked (round 3) | caught by 1 test, 5 |
| The whole expected type asked about for a case (round 3) | caught by 1 test |

All 55 are caught. The case whose relation is not taken survived at first, and now has two
programs in `FOUND`: the expected type is known not to be the case's union, and part of it is
open. The other 54 ran before those two programs were added.

## Manifests

112 lines of `infer_corpus_dump.txt` move, and one of `infer_check_order_pins.txt`. No line
gains an answer. They are the losses above, and reasons for ending early.

## Commands

Those marked (1) ran on `b65a99f9`, which differs from the pushed commit in those two programs
and nothing else. The others are on `8b430955`, which has the pushed commit's files and another
message.

| Command | Result |
|---|---|
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | clean (1) |
| `cargo doc` with `-D warnings`: `borzoi-sema` with all features and with none, and `borzoi-oracle-harness` | clean (1) |
| `cargo test -p borzoi-sema --lib` | 370 passed (1) |
| `cargo test -p borzoi-oracle-harness` | passed (1) |
| `cargo test -p borzoi-sema --test all -- infer_ named_argument resolve_named all_case_groups` | 441 passed (1) |
| `corpus-sweeps.sh sema`, 8 steps, the whole grids and the damage sweep among them | all passed |
| `cargo test -p borzoi` | 1222 unit and 787 integration tests passed, and the 4 in its other targets |
| `corpus-sweeps.sh lsp` | all 5 steps passed |

## Not checked

- The groups of `--test all` not named above.
- The newest `main`. One commit landed during these checks, in the parser (`edcfcac1`). This
  merges with it without a conflict.
- `project-corpus-gate.sh`. I ran no `codex` review, as the brief asks.

## Still wrong, on `main` too

- **A function applied to too many arguments** (#2248). With
  `take (x: int * int) = 1`:

      let f (c: bool) = take (if c then ("s", 1, "s") else (A ("s".Length), 1, "s")) 1

  We publish `Length`, and F# doesn't have it. F# finds that `take ...` is not a function,
  drops the application, and checks each argument against a type of its own
  (`RecordNameAndTypeResolutionsDelayed`). So the first branch fixes the type, and `A` meets
  `string`. We check the argument against `take`'s parameter. FCS rejects every such program.
  In the 74 sets it makes 9 wrong members, in the grid of 2084a, all of them on `main` too.
  Two simpler ones that `main` gets wrong, `take (if c then "s" else A ("s".Length)) 1` among
  them, are silent here.

- What waits for 2081b and 2084a, above.
- `let f p : obj = A (mono p)`, valid, gets `'a -> obj` for `bool -> obj`. 2084a closes this.
- `q.Foo("s".Length)` with `q` of unknown type (#2139).
- The overload of a call whose result F# rejects, above.
- Code FCS checks and keeps no node of: the body of `fun (()) -> e`, and code around a `match`
  whose pattern FCS doesn't get past. Small programs for this are in 2081b's report.
