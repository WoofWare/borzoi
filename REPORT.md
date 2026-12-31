# #2483: give no references list for a type whose name is left unresolved somewhere it can be used

**Commit:** `4f86a6da6` on `claude/explicit-constructor-references-2483`, one commit on `origin/main` (`ba7d25dde`). This round answers Codex round 1, which reviewed the change as `d70773b0c`. The first round's report follows.

## Codex round 1

1. **A type parameter named like the type stopped the list.** Our range for `'T` includes the apostrophe, and the identifier token doesn't. Fixed: an identifier right after `'` or `^` is skipped, declared or used.
   - `handlers_references::a_type_parameter_named_like_the_type_keeps_its_list` has `let h<'T> …` and an inline function with `^T` constraints.
   - It fails with the skip turned off.
2. **The search was quadratic.** It ran `token_at_offset` from the root for every match of the text. Fixed: it goes through each file's identifiers once, in order, compares whole identifiers, and stops at the first unresolved one.
   - The request's span now records `spelling_tokens_visited`.
   - A unit test pins it: 810 identifiers visited for a file of 800 declarations, 1,610 for 1,600. Each declaration adds exactly one.
3. **The exhaustive test was weaker.** Now, when a type is refused for an unresolved spelling with the declaration:
   - it must be refused the same way without it;
   - the target must be a type;
   - and no cursor on that target may get a list.
4. **A buffer with no file got the wrong reason.** The refusal now names a document, not a file: a file's path, or the buffer's URI (`untitled:…`, notebook cells), with the line. `handlers_references::a_buffer_with_no_file_is_named_by_its_uri` pins it.

**Ready for #175.** The check no longer makes the error itself:
- it leaves the place it stopped at (`UnresolvedPlace`: document and line) beside the list in the scan;
- the refusal is made from that at the very end of the request;
- so #175 can return the list with that place, without touching the check.

## Checks in this round

On `d1390c121` (this change on `d722e3827`), all pass:
- `cargo fmt --check`;
- workspace clippy `-D warnings`;
- `cargo doc -D warnings --document-private-items -p borzoi`;
- the lint step;
- `cargo test -p borzoi-corpus-diff --features surface-reference -- --include-ignored …`: 106 + 74 + 6;
- `cargo test -p borzoi`: 1,264 + 827 + 6 + 3;
- every references group with its ignored tests: 52;
- `tools/ci/corpus-sweeps.sh lsp`: 11;
- the exact corpus gate: 0 divergences.

Regenerating the corpus manifest with this round's change moved no line: the probes the check refuses are the ones the first round refused.

`main` then gained #2505 (folds keyed by symbol set). Rebased onto it as `4f86a6da6` without conflict. There, all pass again: fmt, workspace clippy, `cargo test -p borzoi` (1,266 + 827 + 6 + 3), every references group with its ignored tests (52), and the exact corpus gate (0 divergences).

The type-parameter skip's mutation (never skipping after `'` or `^`) fails `a_type_parameter_named_like_the_type_keeps_its_list`; restored.

## Of the refused places, how many were real misses?

Over the whole corpus, 155 types are refused for an unresolved spelling. I sampled 40 at random (seed 7) and classified the place each stops at by reading the line. This is my reading, not checked against FCS place by place; the sample is in the appendix at the end.

| What the stopping place is | Types |
|---|---|
| a real use F# counts, that the old list left out | 25 |
| a module of the type's name (`RunOnUpdateHandlers.invariant`, `ConcreteType.make`) | 9 |
| a union case or record field of the type's name, itself unresolved (`Kind.At`, `Namespace = …`) | 6 |

The real uses are:
- type annotations (`: StabilizationNum`, `Node<'a>`, `Update<'a>`, `WoofWare.Incremental.Cutoff<'a>`);
- constructor calls (`FinalizerAction (action, target)`, `SetPrevEval prev`, `IncrementalBuilder incr`);
- the type qualifying its union case (`StaleResult.AlreadyStale`, `MethodBody.Il`) or its static member (`ComparableSignatureHeader.Make`, `DumpedAssembly.BuildTopLevelTypeDefsLookup`);
- a constraint (`:> IChildVisitor<'TState>`);
- a unit of measure (`-1<stab>`).

So by this sample about five in eight refusals stop at a real missing use, and about three in eight refuse more than they must.

**The 319 probe places from the first round** are the places in the handler differential's sample that ask about these types. Each stops wherever its type's check stops, so the same proportion applies.

## Resolving constructor calls: is there an issue?

I found none for project types. The closest is #2235. It shows that the resolver already answers a bare constructor call of a referenced assembly's class (`Uri "…"`), and declines in modules that declare an active pattern. What it doesn't do is answer `T 3` for a type declared in the project, which is what #2483 needs.

## What's wrong, more widely than the issue says

At `T 3`, the analyzer resolves nothing: hover and go-to-definition say "unbound name". That's true whether `T` has a primary constructor or only an explicit `new`. F# counts the call as a use of `T` (`EntityUse` covers `Item.CtorGroup`, and `ItemsAreEffectivelyEqual` compares by the type). So a type's list leaves out every constructor call, and is empty when those are its only uses.

`new T(4)` is resolved and listed.

## The fix I chose

Teaching the resolver F#'s expression lookup for constructors (values, then union cases, then constructors, with abbreviations and generics) is a change to `sema`, held to FCS, and large. So I took the issue's second option, giving no answer, and made it as narrow as I could while staying sound.

Before a type's list goes out, the handler looks at every identifier in the implementation files that can see the type (its own file and every later one, or the one file analysed alone) that is written as the type's name, or as its name without `Attribute`. If the analyzer recorded nothing there, or only a deferred answer, the request gives no list and says where:

> Find-references can't list every use of this type. Its name is written at `<file>:<line>`, where the analyzer couldn't tell what it means, and it may call the type's constructor there (F# counts `T 3` as a use of `T`).

It isn't counted when:
- it's in a comment, a string or inactive code (those aren't identifiers);
- it declares something else: a module or namespace (in its header or an abbreviation), a field, a union or enum case;
- it's beside a dot whose other side the analyzer resolved to a value: after a value (`t.Status`) it's a member or a field, and before a module's value it's that module.

## It refuses more than constructor calls, and that's right

Measured on WoofWare.Incremental, the unresolved places the check stops at include:
- **constructor calls**: `SetNextEval next` (the issue's case), `RemoveChildEval (parent, childIndex)`, `IncrementalImpl state`;
- **a union case qualified by its type in another file**: `Kind.At (…)`, `BeforeOrAfter.After`;
- **annotations the analyzer leaves unresolved**: `(i : InternalObserver<'a>)`, `abstract Eval<'a> : 'a Node -> …`;
- **an object expression's type**: `{ new InternalObserverEval<_> with …`;
- **a unit of measure**: `-1<stab>`.

F# counts each as a use of the type, and the old list left each out. So these lists were wrong before, and giving none is right.

**Where it refuses more than it must:** some module qualifiers whose module shares the type's name, where the analyzer recorded nothing for either side (`NodeId.invariant`, `RecomputeHeap.increaseHeight`). Those aren't uses of the type. Telling them apart needs the resolver too.

So the 319 places on the corpus are mostly lists that were missing uses, plus some refused only because the analyzer can't tell a module from a type there. I haven't separated the two by count.

If you'd rather refuse less, the narrower option is to look only at constructor-call positions. That leaves wrong lists for annotations and qualifiers in place, which is why I didn't take it.

## The issue's checklist

- **Classes and structs, one or several `new`s, a primary constructor, a generic type, a call from a later file, and a type with a signature file:** `handlers_references::a_type_whose_constructor_is_called_gives_no_list`, which checks the place named in each refusal.
- **A type the analyzer resolves everywhere** (an annotation, `new t(3)`, and a parameter of the same name) keeps its list: `a_type_resolved_everywhere_keeps_its_list`.
- **Rename:** borzoi has no rename handler, so there's nothing to check.

## Tests that moved, and why

- **`references_served_target_exhaustive`:**
  - its three fixtures' types (`Body` twice, `Shape`) are now refused. A later file writes them in annotations (`(b: Body)`, `(x: Shape)`) that the analyzer leaves unresolved, and their old lists left those out;
  - the test now admits that refusal for a type, and only that one, and still requires every fixture's type to be reached;
  - the test of answers recorded earlier pins the number of cursors that had a list and now get this refusal: 96, all on those types, in both modes.
- **`references_refusals`:** it learns the new reason's name. Its manifest doesn't move.

## Mutations, each restored

- Never counting an unresolved place fails `a_type_whose_constructor_is_called_gives_no_list`.
- Counting a declaration's own name too isn't caught: I haven't found a declaration of the type's name that the analyzer leaves unrecorded (a type's own name and a parameter's both have a resolution). Dropping that exception can only refuse more, so I kept it.

## The subagent's search (first round)

A fresh subagent got the code and the issue, but not my reasoning, on a frozen copy with its own build directory. It ran about 280 cases, graded against both the repo's `uses-project` oracle and a small FCS program that calls `GetUsesOfSymbol`, F#'s own find-references.

**No constructor-related gap.** These all either refused or gave FCS's exact list:
- constructor forms: `T 3`, `T(3).N`, `List.map T`, `3 |> T`, inside computation expressions, quotations and interpolated strings, generics, structs, delegates, `inherit T(3)`, object expressions, backticked and contextual-keyword names;
- type positions: `typeof`, `:?`, constraints, annotations everywhere, attributes, units of measure;
- precedence and shadowing;
- the dot exception and `declares_another_name`;
- lexer edge cases and defines.

**One older miss it found, which this change doesn't fix.** Uses written in signature files aren't in a type's list: the signature's own declaration of `T`, and `val f : Q.T -> int` in another file's signature. The check only looks at implementation files, and no constructor call can stand in a signature. This is the references-through-signature bug of #2208, which 2208a is for, so I left it there.

**A false alarm worth knowing for any future oracle.** A call through an abbreviation (`type A = T`, then `A 3`) looks like a missed use to an oracle that groups by declaration site, but F#'s find-references doesn't count it.

## Checks in the first round

On `b1ffb2160` (the same change on `7ffdad020`), all pass:
- `cargo fmt --check`;
- workspace clippy;
- `cargo doc -D warnings -p borzoi`;
- the lint step;
- `cargo test -p borzoi-corpus-diff --features surface-reference -- --include-ignored …`: 106 + 74;
- `cargo test -p borzoi`: 1,263 + 825;
- `tools/ci/corpus-sweeps.sh lsp`: 11;
- the exact corpus gate with the regenerated manifest: 0 divergences.

`main` then gained #2484 (`cst`'s fsyacc test machinery only). After rebasing onto it as `ffb474ad4`, fmt, workspace clippy and every references group with ignored tests included (50) pass again.

This change used its own build directory throughout.

I didn't run codex.

## Appendix: the sample

```
InternalObserverCrate	Smaug123/WoofWare.Incremental/WoofWare.Incremental/Types.fs:567	static member internal make (i : InternalObserver<'a>) : InternalObserverCrate =
StabilizationNum	Smaug123/WoofWare.Incremental/WoofWare.Incremental/OnUpdateHandler.fs:20	CreatedAt : StabilizationNum
PackedTrieEntry	Smaug123/WoofWare.LiangHyphenation/WoofWare.LiangHyphenation/TriePacking.fs:108	let mutable data = Array.create dataSize PackedTrieEntry.Empty
StaleResult	Smaug123/WoofWare.Incremental/WoofWare.Incremental/State.fs:2183	| StaleResult.AlreadyStale -> ()
FinalizerAction	Smaug123/WoofWare.Incremental/WoofWare.Incremental/Gc.fs:26	let finalizer = FinalizerAction (action, target)
SourcedMetadataToken	Smaug123/WoofWare.PawPrint/WoofWare.PawPrint.Domain/MethodInfo.fs:449	reader.ReadUInt32 () |> int |> SourcedMetadataToken.ofInt assembly
AsList	Smaug123/WoofWare.Incremental/WoofWare.Incremental/RecomputeHeap.fs:6	let asList : NodeCrate.AsList =
Node	Smaug123/WoofWare.Incremental/WoofWare.Incremental/Types.fs:564	static member inline make (node : Node<'a>) : NodeCrate = node :> NodeCrate
Expert1Node	Smaug123/WoofWare.Incremental/WoofWare.Incremental/ReduceBalanced.fs:21	Expert1Node.create
MethodInstructions	Smaug123/WoofWare.PawPrint/WoofWare.PawPrint.Domain/MethodInfo.fs:1018	MethodInstructions.Instructions = raw.Instructions
ArrayFold	Smaug123/WoofWare.Incremental/WoofWare.Incremental/Kind.fs:8	| Kind.ArrayFold _ -> "Array_fold"
DotUserInfo	Smaug123/WoofWare.Incremental/WoofWare.Incremental/Types.fs:334	mutable UserInfo : DotUserInfo option
Update	Smaug123/WoofWare.Incremental/WoofWare.Incremental/Incremental.fs:53	let onUpdateThrowing (Observer a) (f : Update<'a> -> unit) =
ConcreteType	Smaug123/WoofWare.PawPrint/WoofWare.PawPrint.Domain/FieldInfo.fs:133	ConcreteType.make assembly declaringType declaringTypeNamespace declaringTypeName typeGenerics
ComparableGenericParameterHandle	Smaug123/WoofWare.PawPrint/WoofWare.PawPrint.Domain/GenericParameter.fs:172	Handle = ComparableGenericParameterHandle.Make paramHandle
Cutoff	Smaug123/WoofWare.Incremental/WoofWare.Incremental/ForAnalyzer.fs:28	let ofCutoff (c : WoofWare.Incremental.Cutoff<'a>) : Cutoff =
RunOnUpdateHandlers	Smaug123/WoofWare.Incremental/WoofWare.Incremental/State.fs:240	Stack.invariant RunOnUpdateHandlers.invariant t.RunOnUpdateHandlers
IncrementalBuilder	Smaug123/WoofWare.Incremental/WoofWare.Incremental/IncrementalBuilder.fs:18	let create (incr : Incremental) : IncrementalBuilder = IncrementalBuilder incr
ComparableSignatureHeader	Smaug123/WoofWare.PawPrint/WoofWare.PawPrint.Domain/TypeDefn.fs:80	Header = ComparableSignatureHeader.Make p.Header
FakeUnit	Smaug123/WoofWare.Incremental/WoofWare.Incremental/FakeUnit.fs:8	let inline ofUnit () = FakeUnit.FakeUnit
SetPrevEval	Smaug123/WoofWare.Incremental/WoofWare.Incremental/RecomputeHeap.fs:125	let eval = SetPrevEval prev
IChildVisitor	Smaug123/WoofWare.Incremental/WoofWare.Incremental/Kind.fs:74	let inline iteriChildren<'a, 'TVisitor, 'TState when 'TVisitor : struct and 'TVisitor :> IChildVisitor<'TState>>
Namespace	Smaug123/WoofWare.PawPrint/WoofWare.PawPrint.Domain/ExportedType.fs:96	Namespace = if nsDef.IsNil then None else Some ns
TypeRef	Smaug123/WoofWare.PawPrint/WoofWare.PawPrint.Domain/TypeRef.fs:28	| TypeRefResolutionScope.TypeRef t1, TypeRefResolutionScope.TypeRef t2 -> t1 = t2
TypeRefResolutionScope	Smaug123/WoofWare.PawPrint/WoofWare.PawPrint.Domain/Assembly.fs:1007	| TypeRefResolutionScope.Assembly r ->
At	Smaug123/WoofWare.Incremental/WoofWare.Incremental/At.fs:15	| Kind.At (t', _) ->
BeforeMainComputationResult	Smaug123/WoofWare.Incremental/WoofWare.Incremental/State.fs:1133	| BeforeMainComputationResult.Invalid ->
Node	Smaug123/WoofWare.Incremental/WoofWare.Incremental/Skeleton/Skeleton.fs:11	Nodes : Node IReadOnlyList
stab	Smaug123/WoofWare.Incremental/WoofWare.Incremental/StabilizationNum.fs:11	let none = -1<stab>
AlarmValue	Smaug123/WoofWare.Incremental/WoofWare.Incremental/Clock.fs:15	TimingWheel.invariant AlarmValue.invariant t.TimingWheel
TypeInfo	Smaug123/WoofWare.PawPrint/WoofWare.PawPrint.Domain/FriendAssemblies.fs:428	IReadOnlyDictionary<TypeDefinitionHandle, WoofWare.PawPrint.TypeInfo<GenericParamFromMetadata, TypeDefn>>
StepFunctionNode	Smaug123/WoofWare.Incremental/WoofWare.Incremental/AlarmValueAction.fs:20	StepFunctionNode.invariant ignore node |> FakeUnit.ofUnit
MethodBody	Smaug123/WoofWare.PawPrint/WoofWare.PawPrint.Domain/MethodInfo.fs:230	| MethodBody.Il instr -> Some instr
VarCrate	Smaug123/WoofWare.Incremental/WoofWare.Incremental/State.fs:1382	Stack.push (VarCrate.make var) t.SetDuringStabilization
Staged	Smaug123/WoofWare.Incremental/WoofWare.Incremental/Staged.fs:8	let stage<'a, 'b> (f : 'a -> 'b) : Staged<'a, 'b> = Staged.Staged f
UnorderedArrayFold	Smaug123/WoofWare.Incremental/WoofWare.Incremental/UnorderedArrayFold.fs:90	| Kind.UnorderedArrayFold t' ->
DumpedAssembly	Smaug123/WoofWare.PawPrint/WoofWare.PawPrint.Domain/Assembly.fs:567	_TopLevelTypeDefsLookup = DumpedAssembly.BuildTopLevelTypeDefsLookup logger assy.Name typeDefs.Values
IfThenElseCrate	Smaug123/WoofWare.Incremental/WoofWare.Incremental/State.fs:1650	Node.setKind testChange (Kind.IfTestChange (IfThenElseCrate.make iTE, Teq.refl))
Layout	Smaug123/WoofWare.PawPrint/WoofWare.PawPrint.Domain/TypeInfo.fs:301	Layout = t.Layout
Expert1Dependency	Smaug123/WoofWare.Incremental/WoofWare.Incremental/ReduceBalanced.fs:36	(Expert1Dependency.create
```
