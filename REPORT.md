# Report for #2081

Commit: `db547a52` on `claude/undecided-expectation-2081`, one commit on `main` at
`f34fcc4b`. It replaces `0862cd8b`. `main` has since gained two commits (`msbuild`,
`print` and tests of `cst`), none of which touch code this uses.

**A correction first.** While porting #2076 I saw that members and receivers
inside a form FCS skips were still being recorded, took it for the crate's
convention, and did not say so in my reports. All my comparisons with `main`
looked only at types, so they could not show it. The review was right.

## The claim

Unless FCS is known to check what is inside a form, nothing from inside is
published: no type, no binder, no receiver and no member, before the faithful
prefix ends and after.

## How it works

There is one primitive, in the new `crates/sema/src/infer/inside.rs`:

- `Gen::inside` answers whether FCS checks what is inside an expression, given
  what is expected of it. It names each form that FCS relates to its expected type
  before its parts, with what that type must be. Anything it cannot show to fit is
  undecided.
- `Gen::walk_inside` acts on the answer. If it is undecided, the prefix ends and
  `Emissions` records nothing until the walk leaves the form.

Both are called in `infer_expr_inner`, which every expression goes through, so
no arm has to remember it. A new form that FCS may skip needs one line in `form_fits`.

It is about 300 lines with its docs, most of them the new file. No type or
interface changed, so I did not treat it as a redesign.

## Which forms FCS may skip

I put 50 forms in 32 places, with four things inside and three things before
them (24,552 programs), and graded `main` on every kind of answer. On `main` these,
and no others, publish something from inside where FCS has nothing:

| Form | FCS goes inside if the expected type is |
|---|---|
| Lambda, whatever its parameters | a function type, each domain fitting its parameter |
| Applied union case | its union |
| Tuple | a tuple; against another type it depends, see below |
| `if` without `else` | `unit` |
| `while` | `unit` |

`let`, `match`, sequences, applications (of a non-function too), method calls
(rejected ones too), operators, conversions and receivers are always checked.

Four ways the expected type can be unknown, all found by the grid:

- a value inference does not type fixed it;
- the prefix has ended;
- it is a flexible argument type (`x: System.IComparable`), which a constraint may
  refuse;
- once the prefix has ended, the right-hand side of a `let` pattern is walked with
  nothing expected of it, though FCS checks it against the pattern:
  `let ((m, n), o) = (A ("s".Length), 1)`.

**Tuples.** Against a known type that is not a tuple, FCS checks the elements only
if the tuple may convert. Inference cannot tell on `main`, so this change declines
them all. #2076, on top, says which it is and brings the right ones back.

## Against `main`, every kind of answer

| Set | `main`: wrong | now: wrong | right to none | anything to wrong |
|---|---|---|---|---|
| 50 forms x 32 places, `"s".Length` and an argument check inside | 5172 | 68 | 2636 | 0 |
| The same, a local and a method call inside | 5220 | 44 | 2562 | 0 |
| #2076's grid (341 files) | 5284 | 1332 | 13637 | 0 |
| Random programs (2305 files) | 99 | 77 | 135 | 0 |
| Grids of statements and `let` patterns | 0 | 0 | 0 | 0 |
| Positions under `unit` | 250 | 0 | 274 | 0 |
| Hand-written sets | 135 | 39 | 43 | 0 |

**Nothing goes to wrong, from right or from none, in any set.** What is still wrong
was wrong before:

- #2084's: a case with the wrong number of fields, or applied to something not
  written as a tuple;
- #2076's: what follows a union case that converts;
- the 77 random ones are receivers before a member that does not exist, where FCS
  records no use. They are right, but my check has nothing to hold them to.

## What valid programs lose

- **After the prefix has ended**: a lambda, case, tuple, `if` without `else` or
  `while` that stands as a statement, or as an argument of a type nothing known has
  fixed; and one in a later branch of a statement.
- **Before it**: a form under a type inference does not know, or under a flexible
  one, even where it does fit (`both g (fun z -> mono p)`, with `g` a function
  inference does not type); and a tuple where another known type is expected
  (`let v = (if b then box 1 else (1, x.Length))`), until #2076.

Real code: the corpus dump loses 96 answers of 25426 alone and 45 of 20283 in
directories. **All are receivers and members. No type and no binder is lost, and
nothing is gained.** 109 lines of that manifest move: 28 are files that lose an
answer, and the others change only in the reasons for a decline. One line of
`infer_check_order_pins` moves too: a lambda where `string` is expected has the new
reason beside its own, and still says nothing. The 59 source lines:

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
src/Compiler/Checking/NameResolution.fs:3300 [receivers] ResolutionInfo.SendEntityPathToSink (sink, ncenv, nenv, ItemOccurrence.UseInType, ad, resInfo, ResultTyparChecker(fun () -> CheckAllTyparsInferrable n
src/Compiler/Checking/NameResolution.fs:4631 [receivers] ResolutionInfo.SendEntityPathToSink(sink, ncenv, nenv, ItemOccurrence.Use, ad, resInfo, ResultTyparChecker(fun () -> CheckAllTyparsInferrable ncenv.am
src/Compiler/Checking/NameResolution.fs:4778 [receivers] let g = ncenv.g
src/Compiler/Checking/NameResolution.fs:4779 [receivers] let amap = ncenv.amap
src/Compiler/Checking/NameResolution.fs:4782 [receivers] ncenv.InfoReader.GetRecordOrClassFieldsOfType(None, ad, m, ty)
src/Compiler/Checking/NameResolution.fs:4797 [receivers] ncenv.InfoReader.GetEventInfosOfType(None, ad, m, ty)
src/Compiler/Checking/NameResolution.fs:4812 [receivers] ncenv.InfoReader.GetILFieldInfosOfType(None, ad, m, ty)
src/Compiler/Checking/NameResolution.fs:4820 [receivers] ncenv.InfoReader.GetTraitInfosInType None ty
src/Compiler/Checking/NameResolution.fs:4825 [receivers] AllPropInfosOfTypeInScope ResultCollectionSettings.AllResults ncenv.InfoReader nenv None ad PreferOverrides m ty
src/Compiler/Checking/NameResolution.fs:4918 [receivers] let minfos = AllMethInfosOfTypeInScope ResultCollectionSettings.AllResults ncenv.InfoReader nenv None ad PreferOverrides m ty
src/Compiler/Checking/infos.fs:2692 [receivers] let SettersOfPropInfos (pinfos: PropInfo list) = pinfos |> List.choose (fun pinfo -> if pinfo.HasSetter then Some(pinfo.SetterMethod, Some pinfo) else
src/Compiler/Checking/infos.fs:2694 [receivers] let GettersOfPropInfos (pinfos: PropInfo list) = pinfos |> List.choose (fun pinfo -> if pinfo.HasGetter then Some(pinfo.GetterMethod, Some pinfo) else
src/Compiler/Service/ServiceAssemblyContent.fs:147 [receivers] let topRequireQualifiedAccessParent = parent.TopRequiresQualifiedAccess false |> Option.map parent.FixParentModuleSuffix
src/Compiler/Service/ServiceXmlDocParser.fs:222 [members] Some(res, pos + (s.Length - res.Length))
src/Compiler/Service/ServiceXmlDocParser.fs:241 [receivers] let res = parser (s.TrimEnd(), 0) |> Option.map snd |> Option.map (fun x -> x - 1)
src/Compiler/SyntaxTree/UnicodeLexing.fs:45 [members] let nBytesRead = reader.Read(chars, start, length)
src/Compiler/TypedTree/GeneratedNames.fs:71 [members] Some(name.Substring(0, markerIndex), line)
src/FSharp.Core/array.fs:1034 [receivers] let srcIdx = maskArray.Length * 0x20
src/FSharp.Core/printf.fs:1451 [members] kfprintf (fun _ -> textWriter.WriteLine()) textWriter format
tests/FSharp.Compiler.ComponentTests/CompilerService/EncMethodDebugInformationTests.fs:679 [members] mutateStream "#GUID" (fun bytes stream -> Array.Clear(bytes, stream.DataOffset, 16)) assemblyBytes
tests/FSharp.Compiler.ComponentTests/EmittedIL/Structure/CodeGenHelper.fs:150 [members] returnType.Name
tests/FSharp.Compiler.ComponentTests/Language/RuntimeAsync/RuntimeAsyncReraiseOwnership.fs:161 [members] let outcome = observe (fun () -> work.WaitAsync(TimeSpan.FromSeconds 30.).GetAwaiter().GetResult())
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
vsintegration/tests/FSharp.Editor.Tests/Helpers/ProjectOptionsBuilder.fs:73 [members] Directory.Delete(projectRoot, true)
vsintegration/tests/FSharp.Editor.Tests/Helpers/RoslynHelpers.fs:38 [members] resolvedImports.Where(fun path -> not (File.Exists(path))).ToList()
vsintegration/tests/FSharp.Editor.Tests/Helpers/RoslynHelpers.fs:43 [members] let loadedImports = resolvedImports.Select(fun p -> Assembly.LoadFrom(p)).ToList()
vsintegration/tests/FSharp.Editor.Tests/QuickInfoTests.fs:24 [members] codeWithCaret.Substring(0, caretPosition)
vsintegration/tests/FSharp.Editor.Tests/QuickInfoTests.fs:25 [members] + codeWithCaret.Substring(caretPosition + caretSentinel.Length)
vsintegration/tests/Salsa/VsMocks.fs:888 [members] let getDocumentInfoResult = (Some(ok,0u,0u,0u,fileName,hier,cookie,Marshal.GetIUnknownForObject(textlines)))
vsintegration/tests/Salsa/VsMocks.fs:893 [members] let findAndLockDocumentResult = (Some(ok,hier,0u,Marshal.GetIUnknownForObject(textlines),0u))
```

## The test

`infer_inside_diff` crosses 24 forms, 31 places, 2 insides and 3 things before them:
4464 programs. Every type, binder, member and receiver published must be one FCS
has. Where the place expects nothing, or a type that fits, the member and the
receiver **must** be published, so declining everything fails too.

## Mutations

The two counts are failures in the two families, or in the one that caught it.

| Mutation | Result |
|---|---|
| Every form taken as checked (`main`) | caught, 10 and 3304 |
| Receivers recorded while muted | caught, 1 and 1714 |
| Member resolutions recorded while muted | caught, 1 and 1714 |
| Local binders recorded while muted | not caught, see below |
| Nodes recorded while muted | not caught, see below |
| The prefix not ended | caught, 10 |
| Lambdas not named | caught, 5 and 1848 |
| Tuples not named | caught, 4 and 208 |
| An `if` without `else` not named | caught, 140 |
| `while` not named | caught, 244 |
| Union cases not named | caught, 3 and 372 |
| A lambda's parameters not compared with its domain | caught, 620 |
| A variable free after the prefix ends | caught, 44 |
| A variable free though FCS may know it | caught, 10 and 172 |
| A flexible argument type free | caught, 28 |
| A case fits only a free type | caught, 8 |
| A case fits any union | caught, 8 |
| A tuple fits any known type | caught, 80 |
| Nothing is ever free | caught, 196 |
| A pattern of structure not compared after the prefix ends | caught, 152 |
| A pattern compared with the whole right-hand side alone | caught, 8 |
| A failed case against another type walked | caught, 10 and 3152 |

The two that nothing catches cannot be: a node or a binder recorded inside is
always discarded by a second barrier as well (check mode's, or the pattern's). The
mute is what stops receivers and members.

## Commands

On `a7907d6b`, through `nix develop`. The pushed commit differs from it only by that
one pinned line, which failed there; I regenerated it and ran the pins and
`infer_inside_diff` again on the pushed commit.

| Command | Result |
|---|---|
| `cargo test -p borzoi-sema --lib` | 370 passed |
| `cargo test -p borzoi-sema --test all -- infer_` | 430 passed, 6 ignored, 1 failed: the pin above, which now passes |
| `cargo test -p borzoi-oracle-harness` | passed (the boundaries table gained a row) |
| `corpus-sweeps.sh` `infer-corpus-diff`, `infer-corpus-dump` | passed |
| `corpus-sweeps.sh` `infer-incremental` | 2 passed |
| `corpus-sweeps.sh` `infer-extension-damage` | 1 passed: 82403 cases, 0 violations |
| `cargo test ... --ignored fold_field_census::` | 1 passed |
| `cargo fmt --check` | clean |
| `cargo clippy`, workspace, and `borzoi-sema --lib` without features | clean |
| `cargo doc -D warnings`, `borzoi-sema` with and without features, and `borzoi-oracle-harness` | clean |

## Not checked

The rest of `borzoi-sema`'s integration tests, the LSP's tests and sweeps, and
`project-corpus-gate.sh`. The LSP uses receivers for completion, so its tests are
worth a run.

## For the reviewer

- `form_fits` is the list to check: is there a form FCS relates first that it does
  not name?
- Expressions inference does not model are not walked, so they need no entry. One
  that starts being modelled does.
