# Report for #2081 and #2084

Commit: `b60c6982dd9451a19300858dec46969cdbe8ad75` on `claude/undecided-expectation-2081`, one commit on `main` at
`fa9e47c1`. It starts from the reviewed `b6c67d82` and replaces it. It closes both
issues, so there is no branch for #2084.

## The second review's four findings

All four are fixed, from `refs/reviews/claude/undecided-expectation-2081/2`.

**1. Any `a = b` was read as a named field.** `may_name_a_field` now asks what FCS's
`TryGetNamedArg` does: a single name on the left (`x`, `?x`; not `a.b` or `(x)`). It sits
beside the resolver's own reading of the shape and shares its code. `let f p = Some
("s".Length = 1)` is typed again. The grid of case arguments has nine such equalities, in
each place a field may be named, and the grid of forms has one more. A throwaway set
crossed 22 left sides with 9 ways to write the argument: none wrong, and the only right
answers lost to a left side that is not a name are in `exception` constructors, which are
not modelled.

**2 and 3. Scans of every variable of a kind.** What `bounded` asked by scanning three
lists is now a mark on the variable's class in the unification table
(`InferTable::mark_var`), and a unification says which marked variables it fixed
(`take_fixed`), so `eq` and `decide` ask nothing when it fixed none. `conversion_operands`
is gone. The list of variables standing for a subtype was also scanned by every decision,
on `main` too; that scan is gone with the rest, since the count below would not hold with
it.

`infer_class_lookups` counts class lookups for a source and one eight times longer:

| Source | Lookups with the old scans | Now |
|---|---|---|
| Declared type variables, a tuple of as many literals | x54.9 | x7.5 |
| Declared type variables, each met by a form | x52.3 | x7.9 |
| Conversions of a literal | x27.4 | x7.9 |
| Conversions of a parameter | x7.6 | x7.6 |
| Conversions, each with a form after it | x7.9 | x7.9 |
| Variables standing for a subtype | x43.6 | x7.9 |

It fails above x8.8. The repo's own cost test counts instructions, which only macOS can,
and no source in it has these lists. A property test holds the marks to a scan over 2048
random runs of unifications.

**4. A receiver's type.** It must now be the type FCS names in its use of the member
(`System.String.Length`), for every receiver in every grid that grades them.

## The first review's three findings

All three are confirmed against FCS, and all three now decline.

| Program | On `b6c67d82` |
|---|---|
| `hash (fun a -> "s".Length)`; so too `compare`, `=`, `<`, `max`, `min` | `Length` and its receiver published |
| `same (fun ((x: int), (y: string)) -> "s".Length)`, with `same (f: 'a * 'a -> int)` | the same |
| `X ("s".Length, 1, 1)`, with `X of int * int` | the same |

**1. Constraints.** A free type variable now carries the constraints on it.
Inference can hold four kinds:

| Constraint | Where it is held | What fits |
|---|---|---|
| `equality`, `comparison` | per variable, in the solver | a tuple (it then falls on the elements); nothing else is taken to |
| Subtype of a type other than `obj` | the class, `VarMark::Bounded` | nothing |
| A conversion's member (`int e`) | the class, `VarMark::Constrained` | nothing |
| Being declared by the function (`let f<'a> ...`) | the class, `VarMark::Declared` | nothing |

It can see no other kind: member (outside those conversions), `null`, `struct`, enum,
delegate, `unmanaged` and default constructor. **No variable carries one unseen**,
because a use of anything declared with one is not typed at all: a value or function
(`function_ty.rs`), a union or its case, a type in an annotation
(`constrained_parameter`), a function head with a `when` or a `^a`. An operand of an
arithmetic operator, and a method's argument, are already checked against an
unknown type.

**2. Shared variables.** A lambda's patterns are checked in order, with a list of the
variables they have fixed. A second pattern that would fix one is declined, across
tuple elements, curried parameters, and between a parameter and the result.

**3. Field count.** #2084 is folded in, as asked.

## Five more, found by looking for a fourth

All are on `main` too.

| Case | Example | What FCS does |
|---|---|---|
| A conversion's operand | `int ("s".Length, 1)` | rejects its type before checking inside |
| A field given by name | `Na (q = "s".Length, 1)`, no field `q` | reports the name and checks nothing; we also gave `q` a wrong type |
| An `exception` constructor | `if b then 1 else Ey "s".Length` | relates it first, as it does a union case |
| A type variable the function declares | `let f<'a> (x: 'a) b = (if b then x else (1, "s".Length))` | lets nothing fix it, and checks nothing inside |
| A pattern FCS does not get past | `fun (:? int) -> "s".Length` | drops the whole lambda, `let` or function |

An active pattern's case is related the same way, but it is an expression only in the
pattern's own body, and there the resolver names none, so nothing inside one is walked,
on `main` or here. The code has no arm for it; a test holds it to saying nothing.

**The declared type variable was found last, and changes more than `Gen::inside`.**
Inference used to apply a relation that fixes one, and only reject the function at the
end. So after `(if b then x else (1, 2))`, a later tuple under `x`'s type was taken to
fit. `decide` and `eq` now undo such a relation and end the prefix
(`Scope::reject_rigid`), as FCS leaves the variable as it was. Only functions that
declare a type variable are affected. No corpus manifest moves for it.

On the last: FCS recovers from most bad patterns and checks what follows. It does
not where parts of one pattern disagree on a type they share, or for a type test. I
tried 153 patterns in 15 places. `is_checked_past` accepts only patterns built of
parts that cannot disagree.

## Every `true`, and what it rests on

| Where | `true` when | Evidence | What else FCS checks first | Status |
|---|---|---|---|---|
| `form_fits`, tuple | nothing expected, or a free variable | becomes a tuple; `equality` and `comparison` pass to its elements | other constraints on the variable | `Unknown` by its class's mark |
| | a known tuple type | elements are checked for any length | none | grid: pair and triple |
| `unit_fits` (`if` without `else`, `while`) | nothing expected | `unit` is taken | none | |
| | a free variable | no constraint on it | constraints | asked |
| | `unit` | the same type | none | |
| `lambda_fits` | nothing expected | fresh types | its patterns | asked for every lambda |
| | a free variable | no constraint; not fixed by an earlier parameter | the same | asked |
| | a function type | each parameter fits its domain, then the rest | its patterns | asked |
| `pattern_fits` | a name or `_` | takes any type | none | |
| | a free variable | no constraint; not fixed before | constraints, sharing | asked |
| | a known type | the annotation is that type, and closed; `()` for `unit`; a tuple by element | none | |
| `application_fits` | not a case | arguments are checked whatever is expected | whether the callee is another constructor | asked |
| | a case as a function | the same (`Propagate` recovers) | none; the prefix ends if a field's type is not sealed | |
| | a case with more arguments | the first is its fields | field count and names | asked |
| `case_fits` | nothing expected, or a free variable | its union is taken | constraints; field count and names | asked |
| | its own union, at any arguments | a case's type is its union at fresh arguments | field count and names | asked |
| `value_fits`, tuple of another length | | elements are checked against fresh types | none | grid |
| `value_fits`, the pattern's variable | | it takes any type | an annotation in the pattern | such a right-hand side is walked with an unknown type |
| `form_fits`, everything else | always | FCS checks the parts whatever is expected | a `let`'s pattern | asked in `infer_let_in` |
| `inside`, a case against another type | the relation is decided | `apply` fails and walks no field | none | |

## #2084

- **Wrong count, or a field given by name**: no field is walked, and the prefix ends.
- **Anything but a written tuple, or a case in parentheses**: FCS checks the argument
  whatever is expected, but against exactly the fields' types, where a written field
  may be a subtype of its own. If every field's type is sealed there is no difference,
  and it is typed as before. If one is not, the argument is still walked, the prefix
  ends, and what needs no decision inside is still published. That is narrower than
  calling it undecided, and the grid holds it to FCS.
- **My first version ended the prefix for both**, and so lost the valid
  `UPair (id (1, "a"))`, which `infer_union_case_diff` requires. That test caught it;
  I changed the code, not the test, and the grid now requires such cases to be typed.
- **A tuple's length counts its stray commas**, as FCS's does: `X ("s".Length, 1,)` has
  three.

The valid program in the issue, `let f p = A (if true then (p, 1) else ("s", 1))`,
gave `string -> D` and now declines.

## Against `main`, every kind of answer

**Nothing goes to wrong, from right or from none, in any set.** Counts are answers:
types, binders, members and receivers. The answers for `main` are from `c20054fe`; the
commits since touch nothing in inference.

| Set | `main`: wrong | now: wrong | to wrong | right to none | none to right | valid functions that lose one |
|---|---|---|---|---|---|---|
| 50 forms x 32 places, `"s".Length` and an argument check inside | 5172 | 4 | 0 | 2458 | 88 | 324 |
| The same, a local and a method call inside | 5220 | 0 | 0 | 2404 | 88 | 326 |
| #2076's grid | 5284 | 315 | 0 | 15001 | 0 | 1071 |
| The first test's grid | 7224 | 0 | 0 | 4038 | 0 | 952 |
| Constraints and shared variables, crossed with places | 1102 | 0 | 0 | 1185 | 8 | 82 |
| Case arguments: field counts, abbreviations, generic unions, exceptions | 478 | 0 | 0 | 492 | 0 | 28 |
| Fields given by name | 752 | 4 | 0 | 703 | 40 | 88 |
| Patterns FCS may not get past | 1334 | 92 | 0 | 1759 | 0 | 228 |
| Random programs | 99 | 77 | 0 | 137 | 0 | 2 |
| Grids of statements and `let` patterns | 0 | 0 | 0 | 0 | 0 | 0 |
| Positions under `unit` | 250 | 0 | 0 | 274 | 0 | 0 |
| Forms where a declared type variable is expected | 4446 | 44 | 0 | 991 | 0 | 64 |
| Equalities where a field may be named | 6134 | 0 | 0 | 10474 | 1120 | 328 |
| Hand-written sets | 135 | 10 | 0 | 57 | 0 | 8 |
| **All** | 37630 | 546 | 0 | 39973 | 1344 | 3501 |

What is still wrong, all of it so on `main`:

- **328 binders**, 315 of them in #2076's grid: a case that converts to `obj`. #2076,
  stacked on this, leaves none.
- **Receivers before a member that does not exist**, in the random sets and the one on
  declared variables: the type is
  right, but FCS records no use to hold it to. I read FCS's own error at each. It names
  the type we give, except that for a tuple or a function it says only that the member
  is not defined, and for one, `q q.X`, only that `q` is `unit`, which is what we give.
- **Types where FCS checks the code and keeps no node**: the body of `fun (()) -> e`,
  and code around a `match` with a pattern FCS does not get past
  (`match (1, 2) with :? int -> ...` types `1`).
- **An active pattern whose body is not of the pattern's own type**, found while
  checking the mutations: `let (|P|Q|) (x: int) = 3`. FCS drops the whole binding; we
  type `x` and `3`. The generated sets above hold none.

**The last two are neither fixed nor filed.** They are about which bindings and nodes
FCS keeps, not about a form's expected type.

## What valid code loses

The corpus dump goes from 25426 answers to 25324 alone, and from 20283 to 20236 in
directories. `b6c67d82` already lost all but 6 of the first and 2 of the second. The
additions are one member in `activePatterns07.fs`, and **the first types to be lost,
four of them**: `C1 (x=1, x = 1)`, `C2 (x=1)` and two more whose fields are given by
name, in files that test that.

No binder is lost and nothing is gained. 64 source lines:

```
buildtools/fsyacc/fsyaccdriver.fs:180 [receivers] let output, outputi = deriveOutputFileNames (generatorState.input, generatorState.output)
src/Compiler/AbstractIL/il.fs:3554 [receivers] mkILFieldSpec (mkILFieldRef (ty.TypeRef, nm, fty), ty)
src/Compiler/AbstractIL/il.fs:4605 [receivers] mkILMethRef (tref, md.CallingConv, md.Name, md.GenericParams.Length, md.ParameterTypes, md.Return.Type)
src/Compiler/AbstractIL/il.fs:4608 [receivers] mkILFieldRef (tref, fdef.Name, fdef.FieldType)
src/Compiler/AbstractIL/il.fs:4614 [receivers] mkILFieldRef (mkRefForNestedILTypeDef scope (tdefs, tdef), fdef.Name, fdef.FieldType)
src/Compiler/AbstractIL/il.fs:4829 [receivers] mkILGenericClass (nm, access, mkILEmptyGenericParams, ilg.typ_Object, [], methods, fields, nestedTypes, props, events, attrs, init)
src/Compiler/AbstractIL/il.fs:6223 [receivers] failwith ("no method named " + nm + " found in type " + td.Name)
src/Compiler/AbstractIL/ilreflect.fs:1734 [members] List.partition (fun (ty: Type) -> ty.IsInterface) constraintTs
src/Compiler/AbstractIL/ilreflect.fs:1620 [receivers] let lab = ilG.DefineLabelAndLog()
src/Compiler/AbstractIL/ilwrite.fs:3352 [receivers] let stringsStreamUnpaddedSize = count (fun (s: byte[]) -> s.Length) strings + 1
src/Compiler/AbstractIL/ilwrite.fs:3355 [receivers] let userStringsStreamUnpaddedSize = count (fun (s: byte[]) -> let n = s.Length + 1 in n + ByteBuffer.Z32Size n) userStrings + 1
src/Compiler/AbstractIL/ilwrite.fs:3361 [receivers] let blobsStreamUnpaddedSize = count (fun (blob: byte[]) -> let n = blob.Length in n + ByteBuffer.Z32Size n) blobs + 1
src/Compiler/AbstractIL/ilwrite.fs:4623 [receivers] writePdb (options.dumpDebugInfo,
src/Compiler/AbstractIL/ilwrite.fs:4624 [receivers] options.embeddedPDB,
src/Compiler/AbstractIL/ilwrite.fs:4625 [receivers] options.pdbfile,
src/Compiler/AbstractIL/ilwrite.fs:4626 [receivers] options.outfile,
src/Compiler/AbstractIL/ilwrite.fs:4629 [receivers] options.signer,
src/Compiler/AbstractIL/ilwrite.fs:4630 [receivers] options.deterministic,
src/Compiler/AbstractIL/ilwrite.fs:4631 [receivers] options.pathMap,
src/Compiler/Checking/MethodCalls.fs:2183 [members] |> Array.mapi (fun i erasedParamTy -> erasedParamTy.PApply((fun ty -> ty.AsProvidedVar("arg" + i.ToString())), m))
src/Compiler/Checking/NameResolution.fs:3300 [receivers] ResolutionInfo.SendEntityPathToSink (sink, ncenv, nenv, ItemOccurrence.UseInType, ad, resInfo, ResultTyparChecker(fun () -> CheckAllT
src/Compiler/Checking/NameResolution.fs:4631 [receivers] ResolutionInfo.SendEntityPathToSink(sink, ncenv, nenv, ItemOccurrence.Use, ad, resInfo, ResultTyparChecker(fun () -> CheckAllTyparsIn
src/Compiler/Checking/NameResolution.fs:4778 [receivers] let g = ncenv.g
src/Compiler/Checking/NameResolution.fs:4779 [receivers] let amap = ncenv.amap
src/Compiler/Checking/NameResolution.fs:4782 [receivers] ncenv.InfoReader.GetRecordOrClassFieldsOfType(None, ad, m, ty)
src/Compiler/Checking/NameResolution.fs:4797 [receivers] ncenv.InfoReader.GetEventInfosOfType(None, ad, m, ty)
src/Compiler/Checking/NameResolution.fs:4812 [receivers] ncenv.InfoReader.GetILFieldInfosOfType(None, ad, m, ty)
src/Compiler/Checking/NameResolution.fs:4820 [receivers] ncenv.InfoReader.GetTraitInfosInType None ty
src/Compiler/Checking/NameResolution.fs:4825 [receivers] AllPropInfosOfTypeInScope ResultCollectionSettings.AllResults ncenv.InfoReader nenv None ad PreferOverrides m ty
src/Compiler/Checking/NameResolution.fs:4918 [receivers] let minfos = AllMethInfosOfTypeInScope ResultCollectionSettings.AllResults ncenv.InfoReader nenv None ad PreferOverrides m ty
src/Compiler/Checking/infos.fs:2692 [receivers] let SettersOfPropInfos (pinfos: PropInfo list) = pinfos |> List.choose (fun pinfo -> if pinfo.HasSetter then Some(pinfo.SetterMethod, Some pin
src/Compiler/Checking/infos.fs:2694 [receivers] let GettersOfPropInfos (pinfos: PropInfo list) = pinfos |> List.choose (fun pinfo -> if pinfo.HasGetter then Some(pinfo.GetterMethod, Some pin
src/Compiler/Service/ServiceAssemblyContent.fs:147 [receivers] let topRequireQualifiedAccessParent = parent.TopRequiresQualifiedAccess false |> Option.map parent.FixParentModuleSuffix
src/Compiler/Service/ServiceXmlDocParser.fs:222 [members] Some(res, pos + (s.Length - res.Length))
src/Compiler/Service/ServiceXmlDocParser.fs:241 [receivers] let res = parser (s.TrimEnd(), 0) |> Option.map snd |> Option.map (fun x -> x - 1)
src/Compiler/SyntaxTree/UnicodeLexing.fs:45 [members] let nBytesRead = reader.Read(chars, start, length)
src/Compiler/TypedTree/GeneratedNames.fs:71 [members] Some(name.Substring(0, markerIndex), line)
src/FSharp.Core/array.fs:1034 [receivers] let srcIdx = maskArray.Length * 0x20
src/FSharp.Core/printf.fs:1451 [members] kfprintf (fun _ -> textWriter.WriteLine()) textWriter format
tests/FSharp.Compiler.ComponentTests/CompilerService/EncMethodDebugInformationTests.fs:679 [members] mutateStream "#GUID" (fun bytes stream -> Array.Clear(bytes, stream.DataOffset, 16)) asse
tests/FSharp.Compiler.ComponentTests/Conformance/PatternMatching/Named/activePatterns07.fs:23 [members] let (|StrLen4|) (param : OtherModule.Foo) (input : string) = let OtherModule.A(value)|
tests/FSharp.Compiler.ComponentTests/Conformance/Types/UnionTypes/E_FieldNameUsedMulti.fs:10 [types] let x = Case1(V1 = 1, V1 = "")
tests/FSharp.Compiler.ComponentTests/Conformance/Types/UnionTypes/E_UnionConstructorBadFieldName.fs:10 [types] let x = Case1(1, V3 = "")
tests/FSharp.Compiler.ComponentTests/EmittedIL/Structure/CodeGenHelper.fs:150 [members] returnType.Name
tests/FSharp.Compiler.ComponentTests/Language/RuntimeAsync/RuntimeAsyncReraiseOwnership.fs:161 [members] let outcome = observe (fun () -> work.WaitAsync(TimeSpan.FromSeconds 30.).GetAwaiter(
tests/FSharp.Compiler.Service.Tests/DeltaMetadata/FSharpDeltaMetadataWriterTests.fs:127 [members] reader.ReadByte() |> ignore
tests/FSharp.Compiler.Service.Tests/DeltaMetadata/MetadataDeltaTestHelpers.fs:1830 [members] let b = reader.ReadByte()
tests/FSharp.Compiler.Service.Tests/DeltaMetadata/MetadataDeltaTestHelpers.fs:1836 [members] reader.ReadByte() |> ignore
tests/FSharp.Compiler.Service.Tests/EditorServiceAsserts.fs:491 [receivers] failwithf "Expected %d overload(s) but got %d:\n%s" expected.Length mg.Methods.Length (describeMethodGroup mg)
tests/FSharp.Test.Utilities/CompilerAssert.fs:533 [receivers] let expectedErrorMsg = expectedErrorMsg.Replace("\r\n", "\n")
tests/FSharp.Test.Utilities/CompilerAssert.fs:534 [receivers] let actualErrorMsg = actualErrorMsg.Replace("\r\n", "\n")
tests/FSharp.Test.Utilities/ProjectGeneration.fs:169 [receivers] match reference.Version with
tests/fsharp/regression/4715/date.fs:12 [members] let set_today (dt:DateTime) = Interlocked.Exchange(&_today, Some (T dt.Date))
tests/fsharp/tests.fs:2104 [members] (fv.FileMajorPart, fv.FileMinorPart, fv.FileBuildPart, fv.FilePrivatePart)
tests/fsharp/tests.fs:2108 [members] (fv.ProductMajorPart, fv.ProductMinorPart, fv.ProductBuildPart, fv.ProductPrivatePart)
tests/fsharp/typecheck/sigs/neg06.fs:406 [types] let c1 = C1 (x=1, x = 1) // error no longer expected here
tests/fsharp/typecheck/sigs/neg06.fs:407 [types] let c2 = C2 (x=1) // no error expected
vsintegration/tests/FSharp.Editor.Tests/Helpers/ProjectOptionsBuilder.fs:73 [members] Directory.Delete(projectRoot, true)
vsintegration/tests/FSharp.Editor.Tests/Helpers/RoslynHelpers.fs:38 [members] resolvedImports.Where(fun path -> not (File.Exists(path))).ToList()
vsintegration/tests/FSharp.Editor.Tests/Helpers/RoslynHelpers.fs:43 [members] let loadedImports = resolvedImports.Select(fun p -> Assembly.LoadFrom(p)).ToList()
vsintegration/tests/FSharp.Editor.Tests/QuickInfoTests.fs:24 [members] codeWithCaret.Substring(0, caretPosition)
vsintegration/tests/FSharp.Editor.Tests/QuickInfoTests.fs:25 [members] + codeWithCaret.Substring(caretPosition + caretSentinel.Length)
vsintegration/tests/Salsa/VsMocks.fs:888 [members] let getDocumentInfoResult = (Some(ok,0u,0u,0u,fileName,hier,cookie,Marshal.GetIUnknownForObject(textlines)))
vsintegration/tests/Salsa/VsMocks.fs:893 [members] let findAndLockDocumentResult = (Some(ok,hier,0u,Marshal.GetIUnknownForObject(textlines),0u))
```

In the generated sets, the valid functions that lose an answer hold a form where
nothing known has fixed its type, a tuple where another known type is expected
(until #2076), a case in parentheses or on something not written as a tuple, or
a named field.

## The tests

| Test | Programs | Right types, binders, members, receivers |
|---|---|---|
| Forms x places x insides, before and after the prefix ends | 8898 | 18750, 24452, 2434, 2620 |
| Lambdas: each pair of parameter patterns x 14 functions that take one | 3960 | 6809, 7537, 556, 556 |
| Forms x where a declared type variable is expected, and x what would have fixed it before | 1408 | 497, 675, 354, 354 |
| Patterns x where they stand | 840 | 762, 1050, 364, 364 |
| Case arguments: 16 heads x lengths x arguments x places | 30528 | 5594 members inside |

Each fails on a wrong answer of any kind, and on silence where an answer is due.
There are also the active-pattern case, the five programs first found, and 15 tests of
receivers on their own (`infer_receiver_at.rs`).

One line of `infer_check_order_pins` moves: a lambda where `string` is expected has the
new reason beside its own, and still says nothing. In `infer_corpus_dump.txt` 122 lines
move: the losses above, and reasons for a decline.

## Mutations

Counts are failures, one per test that caught it.

| Mutation | Result |
|---|---|
| Every form taken as checked (`main`) | caught, 228 and 10 and 2238 and 6512 and 1612 |
| Receivers recorded while muted | caught, 108 and 1 and 1184 and 3348 and 463 |
| Member resolutions recorded while muted | caught, 108 and 1 and 1184 and 3348 and 463 |
| Local binders recorded while muted | caught, 2 |
| Nodes recorded while muted | caught, 10 |
| The prefix not ended | caught, 10 and 686 |
| Lambdas not named | caught, 228 and 5 and 1104 and 3044 |
| Tuples not named | caught, 4 and 328 and 10 |
| An `if` without `else` not named | caught, 192 |
| `while` not named | caught, 296 |
| Union cases not named | caught, 3 and 514 and 992 and 485 |
| A lambda's parameters not compared with its domain | caught, 152 and 976 |
| A variable free after the prefix ends | caught, 52 |
| A variable free though FCS may know it | caught, 10 and 204 and 517 |
| A case fits only a free type | caught, 8 |
| A case fits any union | caught, 24 |
| A tuple fits any known type | caught, 80 |
| Nothing is ever free | caught, 150 and 220 and 7 |
| A pattern of structure not compared after the prefix ends | caught, 184 |
| A pattern compared with the whole right-hand side alone | caught, 8 |
| A failed case against another type walked | caught, 228 and 10 and 2238 and 6296 and 1612 |
| Constraints on a free variable not asked (review 1) | caught, 14 and 300 |
| A shared variable fixed twice allowed (review 2) | caught, 80 |
| A result fixed by a parameter still free | caught, 56 |
| A constraint on a parameter's domain not asked | caught, 52 |
| A wrong number of fields walked (review 3) | caught, 592 and 751 |
| A named field of one read as its value | caught, 398 |
| A named field of several read as its value | caught, 429 |
| An argument not written as a tuple read as fields | caught, 506 |
| A case in parentheses read as one | caught, 222 |
| A case applied as a function keeps the prefix | caught, 442 |
| A case applied as a function never walked | caught, 18 |
| A conversion operand free | caught, 108 and 190 |
| Exception constructors read as functions | caught, 368 and 234 |
| A lambda's patterns not asked | caught, 228 |
| A `let`'s patterns not asked | caught, 252 |
| A function's patterns not asked | caught, 204 |
| A type test passed | caught, 114 |
| Conjunctions passed | caught, 114 |
| Alternatives passed | caught, 38 |
| List elements may differ | caught, 114 |
| Record fields may differ | caught, 76 |
| Both sides of `::` may differ | caught, 38 |
| Both sides of `as` may differ | caught, 76 |
| No pattern passed | caught, 28 and 47 and 12 |
| A function of a flexible field modelled | caught, 440 |
| A function of sealed fields not modelled | caught, 18 |
| A decision may fix a declared variable | caught by `nothing_is_published_from_inside_a_form_that_would_fix_a_declared_type_variable` |
| An equality may fix a declared variable | caught by `nothing_is_published_from_inside_a_form_that_would_fix_a_declared_type_variable` |
| Any equality read as a named field (this review) | caught by `nothing_is_published_from_inside_a_form_fcs_may_not_check`, `nothing_is_published_from_inside_a_form_that_would_fix_a_declared_type_variable`, `a_union_case_is_typed_only_on_its_written_fields` |
| No equality read as a named field | caught by `a_union_case_is_typed_only_on_its_written_fields` |
| Every receiver published as `unit` (this review) | caught by `a_member_of_a_project_type_is_a_census_reason`, `label_types_an_unannotated_receiver`, `every_head_return_and_body_agrees_with_fcs`, `a_union_case_is_typed_only_on_its_written_fields`, `a_lambda_is_walked_only_where_its_parameters_fit_together`, `nothing_is_published_from_behind_a_pattern_fcs_may_not_get_past`, `nothing_is_published_from_inside_a_form_fcs_may_not_check`, `nothing_is_published_from_inside_a_form_that_would_fix_a_declared_type_variable`, `a_body_behind_a_non_simple_parameter_records_nothing_misplaced`, `a_local_inside_a_rejected_method_call_is_not_published`, `a_local_tuple_pattern_may_skip_elements`, `a_local_tuple_pattern_types_each_element`, `a_local_types_from_its_rhs`, `a_pattern_relation_never_retypes_the_rhs`, `a_rejected_member_access_keeps_nothing_in_its_receiver`, `a_sequence_types_as_its_last_statement`, `generated_ill_typed_programs_commit_only_what_fcs_kept`, `generated_ill_typed_programs_with_a_shared_type_variable_commit_only_what_fcs_kept`, `generated_local_lets_and_sequences_agree_with_fcs`, `generated_recovered_programs_commit_only_what_fcs_kept`, `a_later_match_clause_is_walked_after_an_untyped_first_one`, `a_projection_drop_moves_the_overload_gate_only_through_the_index`, `aliased_extension_attribute_defers_the_overload_gate`, `annotated_binding_rhs_member_wakes_and_records`, `a_real_extension_attribute_still_defers_the_overload`, `annotated_receiver_door_is_sealed_by_the_resolver`, `arity_unique_overload_fixes_its_argument_before_checking_it`, `arity_unique_overload_relates_its_return_before_its_arguments`, `augmentation_defers_only_its_own_member_names`, `augmentation_operator_member_defers_only_its_compiled_name`, `auto_open_module_augmentation_defers_only_its_member_names`, `cross_binding_ground_receiver_wakes`, `cross_file_extension_class_defers_the_overload_gate`, `double_paren_tuple_method_call_defers`, `dropped_type_in_the_receiver_namespace_defers_the_member`, `auto_open_module_with_extension_attribute_still_defers_wholesale`, `explicit_open_of_a_clean_namespace_commits`, `enclosing_namespace_extension_defers_the_overload_gate`, `ill_typed_annotated_rhs_still_sound`, `fsharp_core_env_no_longer_defers_unrelated_overload_names`, `indexer_property_defers`, `in_file_augmentation_defers_the_overload_gate`, `inherited_method_resolution_recorded`, `interface_receiver_members_match_fcs`, `inherited_method_call_matches_fcs`, `inherited_method_call_through_value_type_matches_fcs`, `interface_receiver_method_call_defers`, `member_resolution_recorded_for_literal_receiver`, `member_resolution_recorded_on_wake`, `literal_receiver_length_matches_fcs`, `literal_receiver_method_call_matches_fcs`, `member_result_feeding_an_if_matches_fcs`, `method_arg_nested_application_of_param_is_fixed_by_the_parameter`, `method_call_emits_no_receiver_or_argument_node`, `member_result_in_a_tuple_matches_fcs`, `method_call_unit_arg_does_not_block_generalisation`, `method_name_defers`, `method_resolution_recorded_on_wake`, `method_argument_fixes_the_parameter_it_is_checked_against`, `method_call_named_return_matches_fcs`, `multi_dot_chain_wakes_segment_by_segment`, `method_result_in_a_tuple_matches_fcs`, `nested_deferred_method_call_emits_nothing`, `method_then_member_chain_matches_fcs`, `no_member_resolution_on_ambiguity`, `no_member_resolution_on_defer`, `multi_parameter_c_sharp_method_call_commits`, `nested_member_call_argument_grounds_and_commits`, `omitted_out_parameter_fully_supplied_also_defers`, `open_of_extension_bearing_namespace_defers_only_colliding_names`, `omitted_out_parameter_single_candidate_defers`, `overload_argument_checked_against_a_fresh_type_resolves`, `overloaded_call_arity_refuted_loser_commits`, `overloaded_across_chain_zero_arg_commits`, `overloaded_call_type_refuted_loser_commits`, `overloaded_call_with_unrefutable_obj_loser_defers`, `non_extension_attribute_no_longer_defers_the_overload`, `overloaded_call_with_char_arg_type_refutes_string_overload`, `possibly_curried_two_param_method_call_defers`, `root_namespace_extension_defers_the_overload_gate`, `same_file_extension_declaration_defers_the_overload_gate`, `preceding_augmentation_defers_only_its_member_names`, `same_file_plain_auto_open_no_longer_defers_the_overload`, `single_group_two_param_method_call_commits`, `preceding_plain_auto_open_no_longer_defers_the_overload`, `single_params_method_routes_through_the_matcher`, `skipped_member_in_scope_defers_the_overload_gate`, `trailing_comma_argument_list_defers`, `unknown_member_defers`, `unknowable_auto_opens_defer_the_overload_gate`, `unproven_object_base_edge_sinks_the_chain_rather_than_capping`, `value_receiver_method_call_matches_fcs`, `value_receiver_length_matches_fcs`, `wrong_arity_method_call_defers`, `void_method_call_is_unit_and_records_resolution`, `typed_pattern_rhs_member_wakes_too` |
| A marked class free | caught by `nothing_is_published_from_inside_a_form_fcs_may_not_check`, `nothing_is_published_from_inside_a_form_that_would_fix_a_declared_type_variable`, `a_union_case_is_typed_only_on_its_written_fields` |
| A conversion's operand not marked | caught by `nothing_is_published_from_inside_a_form_fcs_may_not_check`, `a_union_case_is_typed_only_on_its_written_fields` |
| A subtype's variable not marked | caught by `nothing_is_published_from_inside_a_form_fcs_may_not_check` |
| A declared variable not marked | caught by `every_declaration_form_agrees_with_fcs`, `nothing_is_published_from_inside_a_form_that_would_fix_a_declared_type_variable`, `every_head_return_and_body_agrees_with_fcs_under_declared_variables` |
| A decision may fix a subtype's variable | caught by `pipes_and_composition_over_assembly_functions_agree_with_fcs`, `every_signature_shape_in_every_use_form_agrees_with_fcs`, `pipes_and_composition_over_in_file_functions_agree_with_fcs` |
| An equality that fixed one forgotten | not caught, see below |
| Two declared variables may merge | caught by `a_unification_reports_exactly_the_marked_variables_it_fixes` |
| A declared variable may be bound | caught by `a_unification_reports_exactly_the_marked_variables_it_fixes`, `nothing_is_published_from_inside_a_form_that_would_fix_a_declared_type_variable` |
| Tainting a declared variable does not reject | not caught, see below |
| Any open variable taken as declared | caught by `an_unannotated_parameter_never_generalises_under_declared_variables`, `every_declaration_form_agrees_with_fcs`, `every_head_return_and_body_agrees_with_fcs_under_declared_variables` |

60 of 62 are caught. The last 15 are this round's, on the pushed commit; the others ran on earlier
forms of it, whose code at those places is the same.

**The two not caught** are rules `main` has, which this round only says in another way:

- **"An equality that fixed one forgotten"**: once an equality has fixed a variable standing
  for a subtype, no later decision is taken. I found no program where one does: none in the
  corpus, in 105 tests of loosened uses, or in 1100 files of random programs. `main`'s scan
  covered the case, so I kept it.
- **"Tainting a declared variable does not reject"**: the same rule dropped on `main` is not
  caught by its unit tests or its 107 tests nearest to it either.

Four survived at first:

- **"A result fixed by a parameter still free"** and **"A constraint on a parameter's
  domain not asked"** were gaps in the tests. `four (fun (y, z) w -> "s".Length)`, with
  `four (f: 'a -> 'a)`, needs the first; `both (fun x -> hash x) (fun ((y: int -> int), z)
  -> "s".Length)` the second. The lambda test now has both, and catches them.
- **"A function's patterns not asked"** was badly written and changed nothing.
- **Active-pattern cases read as functions** hit the arm no program reaches, now gone.

## Commands

All on the pushed commit, through `nix develop`; tests also through `setpriv`, except the
sweeps.

| Command | Result |
|---|---|
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean |
| `cargo clippy -p borzoi-sema --lib -- -D warnings` | clean |
| `cargo doc` with `-D warnings`: `borzoi-sema` with all features and with none, and `borzoi-oracle-harness` | clean |
| `cargo test -p borzoi-sema --lib` | 371 passed |
| `cargo test -p borzoi-oracle-harness` | passed |
| `cargo test -p borzoi-sema --test all -- infer_` | 438 passed, 6 ignored |
| `corpus-sweeps.sh infer-corpus-diff` | passed |
| `corpus-sweeps.sh infer-corpus-dump` | passed |
| `corpus-sweeps.sh infer-extension-damage` | passed: 82403 cases, 0 violations |
| `cargo test ... --ignored fold_field_census::` | 1 passed |
| `corpus-sweeps.sh infer-incremental` | 2 passed |
| `cargo test -p borzoi` | 1161 unit and 771 integration tests passed, 2 and 28 ignored; the 4 in its other targets passed too |
| `corpus-sweeps.sh lsp` | all 6 steps passed |

**None of the LSP's tests moves**: no expectation or manifest of theirs changed.

Failures on the way, none left:

- An earlier form lost the valid `UPair (id (1, "a"))`, and `infer_union_case_diff` failed
  (see #2084 above). Its workspace clippy also failed once, on a `sort_by`.
- `cargo doc` failed on a comment that linked to a private module.
- The damage sweep was once killed for lack of memory, run beside the `infer_` groups.
  It holds some 7 GB. It passed when run without them.
- Four mutation runs were stopped by a time limit, and finished in later runs.

## Not checked

The rest of `borzoi-sema`'s integration tests, and `project-corpus-gate.sh`. No
`codex` review was run, as the brief asks.

## For the reviewer

- `is_checked_past` rests on what I observed, not on a reading of every pattern
  function in FCS. It lists what is safe, so a kind I missed declines.
- `case_application` declines every named field, even a right one, because the names of
  a case's fields are not in the scheme inference reads. **So the valid `Some (x = 1)`,
  which FCS reads as an equality because `Some` has no field `x` and takes any type, is
  typed on `main` and declines here.** No answer in the corpus is lost to it. The resolver knows the
  fields of a case the file declares, so this could be narrowed later.
