# Fix what the review found in `tooling-corpusdiff-grading`

Stack `fix-tooling-corpusdiff-grading`. Branch: `claude/night/fix-tooling-corpusdiff-grading`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/tooling-corpusdiff-grading.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/tooling-corpusdiff-grading` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/tooling-corpusdiff-grading
    git switch -c claude/night/fix-tooling-corpusdiff-grading FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of tooling-corpusdiff-grading`, so the coordinator knows you have finished.

## 1. F# extension members are not counted as undetermined: they match by source name, and one module's extensions of different types are pooled into one method group

R1: wrong on realistic code. In `4f695496f`, at `crates/corpus-diff/src/lib.rs:2148`.

**What goes wrong.** Real code: `open Microsoft.FSharp.Reflection` then `FSharpType.GetRecordFields(typeof<R>, true)`. FCS binds the extension member (only it takes a bool), with declaring entity the module `FSharpReflectionExtensions` and logical name `GetRecordFields`. That module declares `GetRecordFields` once on `FSharpValue` and once on `FSharpType`, compiled as two public statics, `FSharpValue.GetRecordFields.Static` and `FSharpType.GetRecordFields.Static`. Both have source_name `GetRecordFields`, so `MethodGroups::of` finds two statics and counts the use as Overloaded, by pooling methods of two different types. `FSharpType.IsUnion(t, true)` finds one method and is silently NotOverloaded, although it shares its name with an intrinsic member. The type's doc comment, the comment at line 2166, docs/continuous-measurements.md and the commit message all say an F# extension member is counted as `undetermined`. By the code that holds only when the F# assembly's signature pickle was not used, so that no source name was set.

**Evidence.** lib.rs:2147-2148 accepts `m.name == name || m.source_name.as_deref() == Some(name)`, and nothing there reads `m.augmentation`. The comment at lib.rs:2166 says 'Nothing of the name (an F# extension member, whose IL name is not its logical one)'; line 2020 says the same. But crates/assembly/src/fsharp_pickle_merge.rs `val_facts` sets `source_name: Some(v.logical_name)` whenever `compiled_name != logical_name`, and `module_member_vals` keeps vals with the IsExtensionMember bit. FCS gives every extrinsic extension a mangled compiled name (CheckExpressions.fs:1097-1103, `tname + "." + logicalName`, plus `.Static`), and pickles it with the logical name (TypedTreePickle.fs:2974-2975). FSharp.Core reflect.fsi:768 and :955 declare `GetRecordFields` in the one module on `FSharpValue` and on `FSharpType`; :941 and :1015 do the same for `GetExceptionFields`. For an F# extension, infos.fs:764-767 gives the module as the declaring entity. No test in the commit uses an extension member.

**Suggested fix.** In `MethodGroups::of`, return `Undetermined` when any matched method has `augmentation != Augmentation::No`. That makes the documented claim true. Add one `FSharpReflectionExtensions.GetRecordFields` record to the existing FSharp.Core test.

**Second reader.** I found no guard that prevents this. FCS: `MethInfo.DeclaringTyconRef` (infos.fs:767) gives the module for an F# extension, and `LogicalName` is the vref's logical name. fcs-dump therefore emits declaring path `FSharpReflectionExtensions` and logical_name `GetRecordFields`. borzoi: `module_member_vals` keeps vals with the IsExtensionMember bit. `val_facts` sets source_name to the logical name because the pickled compiled name is the mangled `FSharpType.GetRecordFields.Static`. `rebuild_module_member_list` groups claims by IL name, so the two statics are separate groups and each keeps its source_name. `MethodGroups::of` matches on source_name and never reads `augmentation`. It finds two public statics that extend different types and returns Overloaded. For `IsUnion` it finds one and returns NotOverloaded. The type's doc comment, the inline comment and the commit message all say an F# extension member has no member of its name on the entity and is counted as undetermined. That is false whenever the pickle is authoritative, which is the normal case, so the counts are wrong by their own definition. One detail in the report is overstated: docs/continuous-measurements.md says only 'a name with no member on the entity' and does not mention extensions. No test covers an extension member.

## 2. Comments say the documentation signature tells overloads apart, but it cannot separate overloads that differ only in return type

R4: tidiness. In `8569d7743`, at `crates/corpus-diff/src/handler_diff.rs:922`.

**What goes wrong.** A project holds `let a : int = System.Decimal.op_Explicit 1m` and `let b : int64 = System.Decimal.op_Explicit 1m`. FCS binds two different methods, but gives both the signature `M:System.Decimal.op_Explicit(System.Decimal)`. Both uses therefore get the same `Overload::Signature` and the same SymbolId. `grade_references` would still accept an answer for one that lists the other, and `same_as_first_answer` would still merge them. The commit message admits this limit. The three code comments state the opposite without qualification, so a reader of `SymbolId` would think the grader separates every pair of overloads.

**Evidence.** handler_diff.rs, doc of `Overload`: "A member declared outside the project is otherwise named by its name, kind, arity and declaring entity, which two overloads share; FCS's documentation signature tells them apart." lib.rs, doc of `ProjectUse::xml_doc_sig`: "which tells two overloads of one name apart". tools/fcs-dump/Program.fs, above `xmlDocSig`: "what tells two overloads of one name apart". FCS builds the string from argument types only. In InfoReader.fs, `GetXmlDocSigOfMethInfo` returns `"M:"+actualTypeName+"."+normalizedName+genericArity+XmlDocArgsEnc g (formalTypars, fmtps) args` for an ILMeth. For F# values, `XmlDocSigOfVal` appends the return type only when `full` is true, and `GetXmlDocSigOfScopedValRef` passes `false`.

**Suggested fix.** Narrow the comments. In the `Overload` doc, say the signature tells apart overloads that differ in argument types, and that two differing only in return type (`op_Explicit`, `op_Implicit`) share one signature and stay one symbol. Change "tells two overloads of one name apart" the same way in lib.rs and Program.fs. No code change is needed.

**Second reader.** I could not refute this.

**FCS side.** For an IL method, `FSharpMemberOrFunctionOrValue.XmlDocSig` goes to `GetXmlDocSigOfMethInfo`. That returns `"M:"+type+"."+name+genericArity+XmlDocArgsEnc ... args`, and `XmlDocArgsEnc` encodes argument types only. For F# members, `XmlDocSigOfVal` appends the return type only when `full` is true, and both callers in InfoReader.fs pass `false`. So Decimal's `op_Explicit` to int and to int64 both get `M:System.Decimal.op_Explicit(System.Decimal)`.

**Grader side.** `overload()` wraps that string unchanged, and every other `SymbolId` field (name, decl None, assembly, kind, arity, declaring path) is also equal. The two uses therefore share one `SymbolId`, and nothing else in `symbol_id` separates them.

**Comments at the head of the branch.** All three still make the claim with no exception for return type: the `Overload` doc ("which two overloads share; FCS's documentation signature tells them apart"), the `ProjectUse::xml_doc_sig` doc, and the comment above `xmlDocSig` in Program.fs. The commit message states the exception under "Also left out", but the code does not, and I found no later narrowing.

**Label.** The ticket's claim is only that two uses share a `SymbolId` only if they share a signature, and that is met. The behaviour is a declared omission, so only the comment wording is wrong and R4 is right.

I read this from source and did not run it. Running fcs-dump on the two `op_Explicit` lines would confirm that the signatures are identical.

## 3. The pinned reason for TRACE and DEBUG is false: the SDK sets both at evaluation, not in targets at build time

R4: tidiness. In `6700413d9`, at `crates/corpus-diff/tests/project_resolution/served_compilation_diff.rs:81`.

**What goes wrong.** All three fixtures pin `DefineOnlyBuilt("TRACE")` and `DefineOnlyBuilt("DEBUG")` with the reason 'added by the SDK's targets at build time, which the evaluation the LSP serves does not run'. In a plain Debug net10.0 build MSBuild has both symbols at evaluation, before any target runs. The LSP lacks them because its own evaluation differs from MSBuild's, which is a separate defect that modelling the target phase would not fix. The commit's claim is that every difference is 'one the test names with its reason', and for these two the reason is wrong. AGENTS.md repeats it as 'the SDK's build-time defines'.

**Evidence.** docs/sdk-implicit-defines-plan.md, which the reason string cites, tabulates `TRACE` as 'evaluation, before the project body' and `DEBUG` as 'evaluation, after the project body'. It gives MSBuild's evaluation-time value as `TRACE;MINE;DEBUG`, and says 'Why our evaluation also lacks TRACE/DEBUG is not yet diagnosed'. SDK 10.0.401 agrees: FSharp/Microsoft.FSharp.NetSdk.props:20-27 sets TRACE in a top-level `Choose`, and Microsoft.NET.Sdk.FSharpTargetsShim.targets:35 appends the configuration define in a top-level PropertyGroup. Only the NET* family comes from `<Target>`s, in Microsoft.NET.Sdk.BeforeCommon.targets. `sdk_defines()` (line 86) maps all 18 names to the one `SDK_DEFINE` string.

**Suggested fix.** Give TRACE and DEBUG their own reason, for example 'set by the SDK's props and shim at evaluation; the LSP's evaluation lacks it, undiagnosed (#1250)', and keep `SDK_DEFINE` for the NET* names. Reword the AGENTS.md phrase to 'the SDK's implicit defines'.

**Second reader.** Confirmed in SDK 10.0.401. Microsoft.FSharp.NetSdk.props sets TRACE in a top-level Choose. Microsoft.NET.Sdk.FSharpTargetsShim.targets appends the configuration define (DEBUG) in a top-level PropertyGroup. Both run at evaluation, not in a target. The plan document that SDK_DEFINE cites says the same: its table marks both as 'evaluation', gives MSBuild's evaluation-time value as `TRACE;MINE;DEBUG`, and says why borzoi's evaluation lacks them is not yet diagnosed. `sdk_defines()` nevertheless gives TRACE and DEBUG the reason 'added by the SDK's targets at build time, which the evaluation the LSP serves does not run', and AGENTS.md says 'the SDK's build-time defines'. The commit's claim is that each difference is named with its reason, and for these two the reason is false. The pinned set of differences is still correct, so this is a wording defect only.

## 4. The documentation says a declaring entity is found through any assembly that forwards it, but a generic type named through a facade never is

R4: tidiness. In `4f695496f`, at `docs/continuous-measurements.md:693`.

**What goes wrong.** `let xs = ResizeArray<int>()` then `xs.IndexOf 1`. FSharp.Core's pickle names the target of `ResizeArray` through `netstandard`, so FCS reports the declaring entity `` System.Collections.Generic.List`1 `` in assembly `netstandard`. The served env holds that type and netstandard forwards to it, yet the use is counted as `declaring_not_found`. The document says the entity is found 'in the use's assembly or one that forwards it', and describes `declaring_not_found` as an entity 'the env does not hold as one entity'. A reader would take the bucket for missing assemblies, when part of it is every member use on a generic BCL type reached through an FSharp.Core abbreviation.

**Evidence.** `declaring_entity` (crates/corpus-diff/src/lib.rs:2204-2208) accepts a differently named assembly only through `assembly_names_type`. crates/sema/src/assembly_env.rs:6551-6560 documents that 'Only a non-generic top-level type is asked about; any other answers false' and returns false when `generic_parameters` is non-empty. crates/sema/tests/all/infer_member_access_diff.rs:97 records that FSharp.Core's pickle names its BCL abbreviation targets through the `netstandard` CCU. FCS takes an IL method's assembly from its declaring TyconRef's CCU (SymbolHelpers.fs:140-148). The new test's facade case uses only the non-generic `String`.

**Suggested fix.** Narrow the wording: 'in the use's assembly or, for a non-generic type, one that forwards it', and say in the `declaring_not_found` field's documentation that a generic type named through a facade lands there.

**Second reader.** `declaring_entity` accepts an entity only if the canonical assembly names are equal or `assembly_names_type` says yes. `assembly_names_type` returns false for any type with generic parameters, and its own doc comment says so. `canonical_assembly` maps only System.Private.CoreLib, so `netstandard` is not rescued. FSharp.Core defines `ResizeArray<'T>` as an abbreviation of `System.Collections.Generic.List<'T>`, and its pickle names that target through the netstandard CCU. FCS takes the assembly from the tycon ref's CCU (`ccuOfTyconRef`), the same mechanism the repo already records for `string`. So a member use on such a value lands in `declaring_not_found` although netstandard forwards to a List`1 the env holds. docs/continuous-measurements.md says without qualification that the entity is found 'in the use's assembly or one that forwards it', and describes `declaring_not_found` as an entity 'the env does not hold as one entity'. Both are wrong for generic types. The use is counted apart rather than misclassified, so only the wording is at fault. I read the FCS side from source and did not run it; an fcs-dump of `ResizeArray<int>().IndexOf 1` showing assembly `netstandard` would settle it.

