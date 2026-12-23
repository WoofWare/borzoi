# Fix what the review found in `sema-name-order`

Stack `fix-sema-name-order`. Branch: `claude/night/fix-sema-name-order`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-name-order.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-name-order` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-name-order
    git switch -c claude/night/fix-sema-name-order FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-name-order`, so the coordinator knows you have finished.

## 1. Reading past an opened project module commits FSharp.Core's member over the enclosing namespace's own module

R1: wrong on realistic code. In `ba7642139`, at `crates/sema/src/resolve/assembly.rs:1471`.

**What goes wrong.** Three clean files.
1.fs: `namespace N / module Map = let empty = 1`
2.fs: `namespace Demo / module Map = let mine = 1`
3.fs: `namespace N / open Demo / module Use = let v = Map.empty`

FCS tries the modules named Map newest first: Demo.Map (lacks `empty`), then N.Map (has it). It binds the project's N.Map.empty.

We now commit Microsoft.FSharp.Collections.Map.empty. Before this commit we declined with project_path_shadow@explicit_open. Any polyfill has this shape: `module List` or `module Seq` in the file's own namespace redefines an FSharp.Core name, and an opened sibling namespace has a module of the same name without it.

The same exposure exists when the enclosing namespace's module is an assembly's (the pinned-wrong HEEa1Im1 order) and an opened or root project module lacks the name. That used to decline and now commits the implicit open's member.

**Evidence.** - `find_project_module` (lookup.rs:2250-2255) returns the first explicit-open module that merely exists, Demo.Map. `qualified_value_in(Demo.Map, empty)` is then Absent and nothing tries N.Map.
- The walk runs `contributors_in_order`. name_order.rs `in_order` lists every import, implicit opens included, before `EnclosingNamespace`.
- At Demo, `project_module_head_lacks_the_next_segment` is true, so the reading is `ReadPastProjectHead`. The implicit open Microsoft.FSharp.Collections then owns the path and is not a type, so it returns before N is read.
- The grid shows both halves. HEFo0Fe1 is `fcs=Fe ours=deferred:project_path_shadow@enclosing_namespace`, so the only stop is at the enclosing tier, after the implicit opens. HEIm1Fe1 has `fcs=Fe`.
- No cell has three providers, so the manifest cannot show this. At the branch head `shadow_at` only asks about [<AutoOpen>] modules, so it is still wrong there.

**Suggested fix.** Keep the shadow (decline) when the enclosing namespace also declares the head, in the project or an assembly, unless that declaration provably lacks the next segment too. Add the three-file program above as a declining row in resolve_project.rs.

**Second reader.** I traced it and found no guard that stops it. find_project_module returns Demo.Map from the explicit-open tier, because it only asks whether the module exists. qualified_value_in(Demo.Map, empty) is then Absent, and nothing tries N.Map. earlier_file_qualified_member only reads the path as written (Map.empty), so it misses too. In the walk, the as-written root reading is NoMatch. `open Demo` passes every condition of project_module_head_lacks_the_next_segment and becomes ReadPastProjectHead, which bars only readings rooted at a type. in_order lists implicit opens before the enclosing namespace, so Microsoft.FSharp.Collections.Map.empty owns the path. It is rooted at an authoritative module, so it is returned before N is read. FCS's moduleSearch takes the first module named Map that has the member, newest first, which is N.Map. The manifest confirms both halves: HEFo0Fe1 is fcs=Fe and is stopped only at @enclosing_namespace, and HEIm1Fe1 is fcs=Fe. Before the commit the path declined at the explicit open. At the branch head, earlier_auto_open_shadow_at asks only about [<AutoOpen>] modules, so the commit is still wrong there. The label stays: the input is three ordinary, valid files. The word 'any polyfill' is too strong, though. The name must also exist in the referenced FSharp.Core; if it doesn't, the implicit reading is only partial and the walk still declines at the enclosing namespace.

## 2. After `open System`, an earlier file's auto-open `module String` is not asked, and FSharp.Core's `String.concat` is committed

R1: wrong on realistic code. In `45a3db73c`, at `crates/sema/src/resolve/assembly.rs:1222`.

**What goes wrong.** Earlier.fs: `namespace N` / `[<AutoOpen>] module Extensions =` / `module String = let concat (x : int) = x`. Use.fs: `namespace N` / `open System` / `module M = let r = String.concat 1`. FCS keeps every module named `String` in a list, newest first. The enclosing namespace enters after the imports, so it binds N.Extensions.String.concat. We read the explicit open first: `System.String` is a type with no `concat`, so that reading is held as a partial. From then on the veto is never asked. The implicit open's reading (FSharp.Core's String.concat) owns the path and is committed. `open System.Collections.Generic` with a project `module List` that re-declares a `List` function has the same shape. It should decline.

**Evidence.** assembly.rs:1222: `let veto = if fallback.is_none() { shadow_at(prefix) } else { ShadowVeto::None };`. A lower reading with owns_path still returns Resolved while a fallback is held (assembly.rs:1240-1253). The new check is passed only as that `shadow_at` (lookup.rs:4399-4405). The grid shows the hole: HEAq1 is `deferred:project_auto_open_shadow@implicit_open`, but HEOc0Aq1 (an opened class lacking Leaf, plus the auto-open module) is `deferred:no-claim`, so the veto never fired. HEOc0Im1 is `ours=Im`, so an implicit-open reading does commit past that partial. The grid has at most two contenders per cell, so it never combines the three. The commit claims the check is made 'at every reading that is not an explicit `open`'s'.

**Suggested fix.** Do not let a held partial suppress this veto. For example, ask earlier_auto_open_shadow_at before a lower owning reading commits, or return `Occupied` from the `records` closure. Add the three-contender row (partial class, auto-open module, implicit module).

**Second reader.** I traced it and could not refute it. The `System` reading is an explicit open, so earlier_auto_open_shadow_at returns false there. System.String has no `concat`, so the reading is a partial and becomes `fallback`. From then on assembly.rs evaluates `if fallback.is_none() { shadow_at(prefix) } else { ShadowVeto::None }`, so the implicit-open and enclosing-namespace readings are never vetoed. FSharp.Core's String module owns the path and is returned. No earlier branch catches it: HEAq1 declines only at `@implicit_open`, inside the walk. The grid confirms both halves: HEOc0Aq1 is `deferred:no-claim`, so the veto did not fire past the partial, and HEOc0Im1 is `ours=Im`, so an implicit reading commits past it. In FCS, ResolveExprLongIdentPrim searches all modules named String before types, newest first, and the enclosing namespace's auto-open contents are newer than FSharp.Core's. This breaks the commit's claim that the check is made at every reading that is not an explicit `open`'s.

## 3. In a headerless file the new check never fires, so `Option.map` still commits FSharp.Core's

R1: wrong on realistic code. In `45a3db73c`, at `crates/sema/src/resolve/assembly.rs:1306`.

**What goes wrong.** Program.fs with no `module` or `namespace` header (the last file of an exe, or a script): `[<AutoOpen>]` / `module Ext =` / `module Option =` / `let map (x : int) = x`, then `let r = Option.map`. FCS opens Ext when it ends and binds Ext.Option.map. We commit FSharp.Core's Option.map. The same program under `module M` declines, and that is the only form the new test covers.

**Evidence.** this_file_auto_open_module_may_supply iterates `self.index.auto_open_module_paths`. decls.rs:1922-1925 writes that list only `if !self.lexical.anonymous_root`. The full list is `lexical_auto_open_paths`, documented in indexes.rs:171-174 as including the anonymous root's, 'which auto_open_module_paths leaves out'. nested_auto_open_module_may_supply also needs is_real_project_module, whose same-file set real_nested_module_exports is guarded the same way (decls.rs:1932-1937). Nothing else stops a two-segment path: classify_same_file_module_qualified_case returns Miss below three segments (lookup.rs:4997), and decls_contribution pushes no mark for a plain nested module.

**Suggested fix.** Iterate `lexical_auto_open_paths`, and test for a module with `declared_in(auto_open).get(head).module`, as same_file_auto_open_supplies_head (lookup.rs:5746) already does. Add the headerless row to the test.

**Second reader.** I traced it and could not refute it. nested_module calls record_auto_open_module, and inserts into real_nested_module_exports, only when `!anonymous_root`. In a headerless file this_file_auto_open_module_may_supply therefore iterates an empty list, and is_real_project_module would be false too. No other guard fires. nested_module_locals is rolled back when Ext ends. fold_back_path returns None for an anonymous root, so only decls_contribution's marks are pushed, and that function adds nothing for a nested module that is not auto-open. The walk then commits FSharp.Core's Option.map. FCS folds Ext into the rest of the file and binds Ext.Option.map. The commit claims the check for `this file's A` and does not exclude headerless files. Its test uses only `module M`.

## 4. A companion module is read past although the measure type of that name beside it is invisible to the projection, so a lower-priority type commits where FCS binds the measure

R2: wrong on contrived input. In `16d46c76d`, at `crates/sema/src/assembly_env.rs:6065`.

**What goes wrong.** Referenced F# library: `namespace Lib` / `[<AutoOpen>] module Units = [<Measure>] type m  [<Measure>] type s  [<Measure>] type Speed = m / s  module Speed = let zero = 0.0<Speed>`. Another reference declares a class `Other.Speed`. Source: `module Use` / `open Other` / `open Lib` / `let f (x : float<Speed>) = x`.

FCS enters Units' types when `Lib` is opened, so its latest arity-0 `Speed` is the measure `Lib.Units.Speed`, and it binds that.

Before this commit the child module with source name `Speed` stopped the walk at `Lib`, and we declined. Now the module is authoritative and the name is bare, so the walk reads past `Lib` and commits `Resolution::Entity(Other.Speed)`, a wrong target.

Two variants go wrong the same way:
- `earlier_file_type` makes the same call. With an earlier file's `App.Speed` and a use in `namespace App` after `open Lib`, it now gets NoMatch and can go on to commit the earlier file's type.
- `[<MeasureAnnotatedAbbreviation>] type Id<[<Measure>] 'm> = System.Guid` with a companion `module Id` is hidden too.

I inferred FCS's answer from its source; I did not run it.

**Evidence.** - assembly_env.rs:6065 stops a bare name only on `(hides || !bare || !self.is_authoritative_module(child))`. It relies on the hidden type itself being another entry in `children(module)`.
- That entry does not exist for a measure abbreviation. `apply_abbreviation_markers` in crates/assembly/src/fsharp_pickle_merge.rs:3031 has `if entity.typar_kind == TyparKind::Measure { return Ok(()); }`. Line 3028 also returns when `type_abbrev` is None, which is the MeasureAnnotatedAbbreviation case: CheckDeclarations.fs:3350 sets the abbreviation only `if not hasMeasureableAttr`.
- fsc writes no TypeDef for either. In IlxGen.fs GenTypeDef, `if tycon.IsTypeAbbrev then None` and `TMeasureableRepr _ -> None`.
- The assembly is still `Modelled` and authoritative, so neither `hides` nor the unknowable-abbreviation veto fires.
- The module does get the source name `Speed`. CheckDeclarations.fs:2737 gives a module the suffix when `Set.contains nm typeNames`, and `entity_source_name` strips it.
- Measure arguments go through this walk: `resolve_type` calls `self.resolve_type(arg)` for each `Type::App` argument, which reaches `resolve_type_path(&segs, 0)`.
- The new doc comment and the commit message both say a type of any arity and an abbreviation still stop a bare name.

**Suggested fix.** Let a module child past only when it carries no `Module` suffix, that is, when `entity.source_name` is None or equals `entity.name`. fsc adds the suffix by itself exactly when a type of that name sits beside the module, so a suffixed companion should keep declining. FSharp.Core's `Checked`, `Unchecked` and `OperatorIntrinsics` are plain modules, so they still read past. Narrow the claim to 'an F# module with no companion type', and add a fixture row with a measure abbreviation and its companion module.

**Second reader.** I found no guard that stops it.
- `apply_abbreviation_markers` (fsharp_pickle_merge.rs) returns early when `type_abbrev` is None, and again when `typar_kind == Measure`. So `[<Measure>] type Speed = m / s` gets no marker, and fsc writes no TypeDef for it (IlxGen GenTypeDef: `IsTypeAbbrev -> None`).
- The pickle still decodes in full, so the assembly is authoritative. That means no dropped type, no unknowable-abbreviation veto, and `hides` is false.
- `ComputeModuleOrNamespaceKind` gives the companion module the `Module` suffix, and `entity_source_name` strips it. The child is therefore named `Speed` and is an authoritative module.
- For a bare name, `auto_open_child_may_root_type_path_at` now lets that child past. The parent commit's name-only veto stopped there.
- `assembly_type_path_core` finds nothing at `Lib.Speed`, so the walk goes on to `open Other` and commits `Other.Speed`.
- `resolve_type` does send the argument of `float<Speed>` through this path at arity 0.
- FCS adds every tycon of an auto-open module to its type tables, measures included, and the latest `open` wins, so it binds the measure.

This turns a decline into a wrong target, and it contradicts the commit's claim that a type of any arity or an abbreviation still stops a bare name. The same gap without a companion module existed before this commit; the companion case is new. It needs a same-named type in another reference, so the input is contrived and R2 is right. FCS's answer is read from its source; an fcs-dump run on the fixture would confirm it.

## 5. The "provably lacks x" proof misses two kinds of union case the module does supply

R2: wrong on contrived input. In `ba7642139`, at `crates/sema/src/resolve/assembly.rs:1499`.

**What goes wrong.** Earlier file: `namespace Demo / module Map = type T = Empty`, where `Empty` names no type, so F# reads a one-case union. Use: `module Use / open Demo / let v = Map.Empty`, with an env whose Microsoft.FSharp.Collections.Map holds a value `Empty` (the test helper's own env).

FCS binds Demo.Map.T.Empty with no error. We commit the assembly's Map.Empty.

With the real FSharp.Core, whose Map module has no `Empty`, the partial reading is applied instead. The head `Map` is then recorded as FSharp.Core's Map module, where FCS names Demo.Map.

`[<RequireQualifiedAccess>] type T = | Empty` in the module behaves the same. FCS still binds that case through the module, reporting an error.

Both declined before this commit.

**Evidence.** - `exports_anything_at` reads only `value_exports`, and `binds_along_path` reads that plus type, module and type-qualified paths.
- `export_require_qualified_case` (decls.rs) sets `qualified: None`, so the case never enters `value_exports`.
- `ExportDeclKind::OpaqueCase` (model.rs:2526) pushes only to `opaque_cases`. Neither kind marks the container hidden, so `project_module_names_enumerable` stays true.
- `contested_qualified_expression` returns None for a single declaration, so nothing declines earlier.
- FCS `ResolveExprLongIdentInModuleOrNamespace` returns a non-RQA case at once, and an RQA case through `tyconSearch +++ moduleSearch +++ (fun _ -> unionSearch)`.
- The complete index already exists. `member_decl_files` is documented as holding "union cases with or without [<RequireQualifiedAccess>] ... possible cases and externs", and `declares_member_at` (model.rs:982) reads it.

**Suggested fix.** Delete `exports_anything_at` and ask the existing `ProjectItems::declares_member_at` instead, here and in `nested_auto_open_module_may_supply`. Add the two rows (`type T = Empty`, and the RQA union) to the test that lists the ways a module may hold the name.

**Second reader.** decline_abbreviation_case publishes `type T = Empty` only as ExportDeclKind::OpaqueCase. FileExportIndices::derive puts that in opaque_cases, plus member_decls through member_path. It does not reach value_exports, nested_module_paths, type_paths or the hidden-value markers. The record_project_name_shadow call fills this file's own index, and derive does not carry that across for an OpaqueCase. So project_module_names_enumerable is true, and binds_along_path and exports_anything_at are both false. The module 'provably lacks' a case it has. contested_qualified_expression returns None because there is only one declaration, so nothing declines earlier. An [<RequireQualifiedAccess>] case is exported with qualified: None and gets only a type-qualified path, so it is missed the same way. FCS's ResolveExprLongIdentInModuleOrNamespace returns the plain case at once through TryFindTypeWithUnionCase, and the RQA case as its last search. With an assembly value of the name we commit that value. With the real FSharp.Core the partial reading is applied, which records FSharp.Core's Map module on the head where FCS records Demo.Map. Both declined before. declares_member_at reads member_decl_files, which holds both kinds.

## 6. The bar on type readings is not set when the assembly half at the read-past prefix is a module that also lacks the name

R2: wrong on contrived input. In `ba7642139`, at `crates/sema/src/resolve/assembly.rs:126`.

**What goes wrong.** References: a class `Lib.Map` with static `empty`, a module `Demo.Map` without `empty`, and FSharp.Core's Map module with `empty`.
Earlier project file: `namespace Demo / module Map = let mine = 1`.
Use: `module Use / open Lib / open Demo / let v = Map.empty`.

FCS asks every module named Map before any type, so it binds FSharp.Core's Map.empty. We commit Lib.Map.empty. Before this commit the path declined at `open Demo`.

This is the case the commit's two review rounds meant to close. Their tests use an env with no assembly `Demo.Map`.

**Evidence.** - After reading past the shadow, `assembly_path_records` returns `AssemblyPath::Resolved { payload, owns_path }` unchanged when the assembly half is not rooted at a type, including when `owns_path` is false. Only `NoMatch` becomes `ReadPastProjectHead`.
- In `resolve_assembly_path_over_rooted`, `types_barred` is set only by `ReadPastProjectHead`. The partial just becomes `fallback`, and the lower `open Lib` reading, which owns the path and is rooted at a class, returns `Resolved`.
- That contradicts the function's doc: "once the walk has read past a project declaration at the head ... such a reading declines".

**Suggested fix.** Return `ReadPastProjectHead(cause)` for a non-owning assembly half too, dropping that partial, so the bar is always set once a project head is read past. Add an assembly `Demo.Map` without `empty` as a third row of a_type_reading_does_not_commit_past_a_project_module_read_past.

**Second reader.** After the shadow is read past, assembly_path_records returns a Resolved reading unchanged whenever it is not rooted at a type, including when owns_path is false. An assembly module Demo.Map without `empty` gives exactly that: StaticLookup::Absent sets owns_path to false, and the head is an authoritative module. In resolve_assembly_path_over_rooted that arm only fills `fallback`. types_barred is set only by ReadPastProjectHead, so it stays None. The next reading, `open Lib`, owns Lib.Map.empty and is returned. FCS runs moduleSearch before tyconSearch, so it binds FSharp.Core's Map.empty. The path declined at `open Demo` before this commit. The function's doc says a type-rooted reading declines once a project head has been read past, and the commit's stated exceptions (a type at a higher tier, a top-level module read as written) don't cover this one. The existing test's env has no assembly Demo.Map. The input is contrived, so R2 is right.

## 7. `open Operators.Checked` inside a project `module Operators` now binds the project's nested module; before this commit it bound FSharp.Core's

R2: wrong on contrived input. In `b51c7b654`, at `crates/sema/src/resolve/lookup.rs:1125`.

**What goes wrong.** `namespace N` / `module Operators =` / `module Checked = let int (x : float) = 42` / `module Use =` / `open Operators.Checked` / `let v = int 3.0`. N.Operators is still being defined, so its name is not in scope in its own body. FCS opens only FSharp.Core's Operators.Checked, and `int` is Operators.Checked.int. The candidate N.Operators.Checked is not the module being defined; it is reached through it. So it is kept, and this commit ranks it above the implicit opens. `int` commits N.Operators.Checked.int. Before the reorder, FSharp.Core's module was applied last and won, which was right.

**Evidence.** names_a_module_being_defined (lookup.rs:1171) is `path.len() > namespace_depth && container_path.starts_with(path)`. With container_path [N, Operators, Use] and path [N, Operators, Checked] that is false, so the candidate is pushed in tier 2, ahead of `shortening(true, ..)`. is_project_module_path accepts it through nested_module_exports. The groups are applied lowest priority first (decls.rs, `group_paths.iter().rev()`), so the project's `int` is pushed last and wins. The doc comment gives the reason for the exclusion, 'such a module is not in scope by that name inside its own body', and that reason covers this path too.

**Suggested fix.** Test the head FCS looks up instead of the whole path: leave out the candidate at `k` when `container_path[..k] + written[0]` names a module being defined. Make open_names_a_module_being_defined_beside_an_assembly_half go opaque for the same candidates.

**Second reader.** I traced it and could not refute it. With container_path [N, Operators, Use], the candidate at k=1 is [N, Operators, Checked]. It is in nested_module_exports, so it is a project module. names_a_module_being_defined tests `container_path.starts_with(path)`, which is false, so the candidate is kept in tier 2, ahead of the implicit opens. open_names_a_module_being_defined_beside_an_assembly_half compares [Operators, Use] with [Operators, Checked] and is false. may_name_unlent_module finds no auto-open parent. The groups are applied lowest priority first, so the project's `int` is pushed last and is committed. In FCS the module being defined is not in scope by name in its own body, so `Operators` means only FSharp.Core's module. That is the same rule the commit probed for `open Checked` inside `module Checked`. Before the reorder the implicit-open group was applied last and gave the right answer, so this is a regression.

## 8. An earlier file's `[<AutoOpen>] module private` is in scope in the same namespace, but is never asked

R2: wrong on contrived input. In `45a3db73c`, at `crates/sema/src/resolve/assembly.rs:1356`.

**What goes wrong.** Earlier.fs: `namespace N` / `[<AutoOpen>]` / `module private Auto =` / `module Option = let map (x : int) = x`. Use.fs: `namespace N` / `module M = let r = Option.map`. `private` on a module of namespace N means accessible anywhere inside N, in any file. FCS opens Auto and binds N.Auto.Option.map. We commit FSharp.Core's Option.map.

**Evidence.** earlier_auto_open_module_may_supply_at reads preceding.auto_open_modules_directly_in, and model.rs:2502 fills that set only `if effective_auto_open && !*private`. The commit message says this is 'Not addressed ... unverified', but the answer can be read from source. ComputeAccessAndCompPath gives `private` the enclosing access path (CheckExpressions.fs:1234). canAccessCompPathFrom accepts any path under it in the same assembly (TypedTreeBasics.fs:551). AddModuleOrNamespaceRefsToNameEnv folds an AutoOpen module without checking its accessibility. The repo agrees: docs/sema-accessibility-collapse-foundation.md:83 has 'value in `module private M` | within `N`', and infer_preceding_type_diff.rs says 'A `private` module: in scope from its namespace'.

**Suggested fix.** Keep the paths of earlier files' private auto-open modules in a separate set used only to decline, and ask it when the enclosing namespace is the module's parent.

**Second reader.** I traced it and could not refute it. model.rs pushes to auto_open_module_paths only `if effective_auto_open && !*private`, and auto_open_modules_directly_in reads only that list, so a private auto-open module is never asked. The FCS source settles the visibility question the commit left as unverified. ComputeAccessAndCompPath gives `private` the enclosing access path (N). canAccessCompPathFrom accepts any site under N in the same assembly. ImplicitlyOpenOwnNamespace passes the environment's access rights, and AddModuleOrNamespaceRefsToNameEnv folds the contents of an AutoOpen module. So a later file in namespace N binds N.Auto.Option.map while we commit FSharp.Core's. The repo's own accessibility table says the same. The commit discloses the gap, but the result is a wrong commit, not a decline.

## 9. With an `open type` in scope, the root reading commits without asking an earlier file's auto-open module

R2: wrong on contrived input. In `45a3db73c`, at `crates/sema/src/resolve/lookup.rs:4342`.

**What goes wrong.** Earlier.fs: `namespace N` / `[<AutoOpen>] module Auto =` / `module Lib =` / `module Calc = let zero = 1`. A referenced assembly has root namespace Lib with a module Calc holding `zero`. Use.fs: `namespace N` / `open type System.Math` / `module M = let v = Lib.Calc.zero`. FCS binds N.Auto.Lib.Calc.zero. We commit the assembly's Lib.Calc.zero. Without the `open type` line, the new veto declines this path.

**Evidence.** A successful `open type` raises only `unmodelled` (decls.rs), so the path takes the `qualified_paths_unmodelled()` branch. That branch resolves the root reading, compares it with each contributor's assembly_path_records, and commits it when none differs. earlier_auto_open_shadow_at is called only in the last `else` branch (lookup.rs:4399). The contributor N gives NoMatch because N.Lib is not a project path, so nothing differs. Type position is safe: decide_type_path declines on opacity.any().

**Suggested fix.** In that branch, also decline when earlier_auto_open_shadow_at holds for any contributor.

**Second reader.** I traced it and could not refute it. A resolvable `open type System.Math` raises only `unmodelled`. bare_or_dotted_heads_unknowable is `value || dotted`, so the path still enters the qualified block and takes the qualified_paths_unmodelled branch. That branch compares the root reading with each contributor's assembly_path_records and never calls earlier_auto_open_shadow_at. Prefix N gives NoMatch, because the project path is N.Auto.Lib and not N.Lib. So nothing differs and the root's Lib.Calc.zero is committed. this_file_auto_open_module_may_supply looks only at this file. In FCS, N.Auto.Lib enters after the assembly's root namespace Lib, so it is searched first. Without the `open type`, the last branch vetoes this path.

## 10. The reason for not asking about types, 'cannot hold a dotted tail', is false in expression position, where we commit the assembly's static

R2: wrong on contrived input. In `45a3db73c`, at `crates/sema/src/resolve/assembly.rs:1398`.

**What goes wrong.** `module M` / `open System.IO` / `[<AutoOpen>]` / `module Auto =` / `type Path = { X : int } with static member GetTempPath () = ""`, then `let v = Path.GetTempPath ()` after it. No module is named Path, so FCS searches the types of that name, newest first, and binds Auto.Path.GetTempPath. We commit System.IO.Path.GetTempPath. The answer was the same before this commit, but the new comment and the commit message say the case cannot arise.

**Evidence.** assembly.rs:1398: 'A type or abbreviation of the head's name cannot hold a dotted tail and is not asked'. The message says the same: 'it holds no dotted tail'. A type's static members are such a tail in `T.x`. type_member_path looks only at the enclosing containers, not inside Auto. A record or union pushes no mark for its name (type_slot_class gives Keeps, and type_group_contributions records only the other classes). The expression walk never reads auto_open_type_shadow_names. For types too, the doc at types.rs:2885-2893 records an fsc-verified abbreviation (`type Demo = System.Environment`, `Demo.SpecialFolder`) that does own a dotted tail.

**Suggested fix.** Limit the statement to type position and list the expression case as not covered. Or decline a dotted head in auto_open_type_shadow_names when the assembly reading roots at a type.

**Second reader.** I traced it and could not refute it. nested_auto_open_module_may_supply returns false because M.Auto.Path is a type and not a real module. type_member_path searches only the containers on container_path, so it does not look inside Auto. A record without attributes has slot class Keeps, so neither the fold nor the contributions push a mark for its name. The local shadow is rolled back when Auto ends. The explicit open System.IO then commits the static System.IO.Path.GetTempPath. In FCS no module is named Path, so tyconSearch tries the types of that name, newest first, and Auto.Path has the static. The wrong answer predates the commit. The new doc sentence, 'A type or abbreviation of the head's name cannot hold a dotted tail and is not asked', is false for expression position, where this helper is also used.

## 11. An earlier namespace's union case or exception also takes `T.X`, but the reworded comment says a namespace holds no such value

R2: wrong on contrived input. In `398fa0444`, at `crates/sema/src/resolve/lookup.rs:7545`.

**What goes wrong.** Earlier.fs: `namespace Proj` / `type T = | Leaf | Other`. M.fs: `module M` / `type Proj =` / `static member Leaf (x : 'a) = 0` / `let v = Proj.Leaf`. FCS asks the namespace Proj first and binds the union case Proj.T.Leaf. We commit the same-file static member. `exception Leaf` in the namespace does the same.

**Evidence.** The comment reads 'NAMESPACES do not contest: one holds no value for a 2-segment *expression* residual (values never live directly under one), and FCS backtracks past it to the lexical type'. FCS's ResolveExprLongIdentInModuleOrNamespace (NameResolution.fs:3372-3395) returns an exception or a non-RQA union case of the name before it looks at types. Issue 1415 says it too: 'A namespace can own one as a type (a constructor call), a union case or an exception'. head_container_holds_earlier_type asks only exported_type_by_id. The commit message lists exceptions, values and 'the earlier-file case' as left out, but the code comment states the opposite rule.

**Suggested fix.** At the same path, also ask the export history (ProjectItems::exports_anything_at, which already covers cases and exceptions). At the least, correct the comment and name union cases among what is not asked.

**Second reader.** I traced it and could not refute it. head_contested_by_project_module leaves namespaces out. head_container_holds_earlier_type asks only exported_type_by_id for Proj.Leaf, and a union case's own path is not a type path (its type is Proj.T). So the same-file static member is committed. In FCS, ResolveExprLongIdentInModuleOrNamespace returns an exception or a non-RequireQualifiedAccess union case of the name before it looks at types, and the module and namespace search runs before the type search. Issue 1415 names union cases and exceptions explicitly. The commit narrows its claim to types and lists exceptions and values as left out. It does not clearly name union cases, and the reworded comment still says a namespace holds nothing else for the residual and that FCS backtracks past it.

## 12. The two "still_occupies_it" tests pass with the type-of-the-name condition removed, and that condition does stop a wrong commit in a shape no test holds

R3: a test checks less than it claims. In `408e96ecd`, at `crates/sema/tests/all/resolve_project.rs:404 (and :428); the condition is crates/sema/src/resolve/assembly.rs:1537`.

**What goes wrong.** Drop `!self.project_type_named(name)` from `bare_type_reads_past_a_project_module`.

Input: the env holds an assembly class `Lib.Map<'a,'b>`. A.fs is `namespace N / type Map<'a,'b> = { K : 'a; V : 'b } / module Map = let mine = 1`. B.fs is `module Use / open Lib / open N / let f (x : Map<int,int>) = x`.

With the condition, the `open N` reading is Occupied, `earlier_file_type` declines with earlier_type_opened_over, and that is sound. Without it, the explicit-open walk in `earlier_file_type` reads past `N.Map` and completes at `Lib.Map`, so `earlier_file_type` returns None. The full walk then commits `Lib.Map`. FCS binds the project's `N.Map`, because the latest open wins.

The two tests named for this property only write `open N`, with the assembly type under an implicit open. There the walk over explicit opens finds nothing, and `earlier_file_type` declines anyway with EarlierTypeOutsideNamespace, so they pass with the condition deleted.

**Evidence.** I traced this by reading; I did not run it.

- The commit message says that dropping this condition "fails no test: every shape I could build that reaches them is declined first", and that the condition is kept only because the claim states it.
- types.rs, `earlier_file_type`: it walks only the ExplicitOpen contributors through `assembly_type_path_core`. `TieredResolution::Resolved { .. } => return None` hands over to the full walk. `ShadowDeferred(_)` declines as EarlierTypeOpenedOver. The later check `namespace.is_empty() || ...` declines as EarlierTypeOutsideNamespace, which is what catches the existing tests.
- assembly.rs:1537-1541: with the first condition gone, `is_real_project_module([N, Map])` holds (model.rs pushes a nested `module Map` to `real_nested_modules` whether or not a companion type exists), and `project_shadow_cause([N])` is None, as in the passing first test.
- resolve_project.rs:404-424: the env is `fsharp_core_class_env(COLLECTIONS, "Map")`, the source is `module Use\nopen N\n...`, and the assertion is only `!matches!(got, Some(Resolution::Entity(_)))`.
- The doc comment on :404 says the module reading stops the walk because a project file declares the type. The test does not check that.

**Suggested fix.** In both tests, build the env with `fsharp_core_class_env(&["Lib"], "Map")` and write `module Use\nopen Lib\nopen N\n...`. The existing assertion then fails when the condition is removed. No product change is needed.

**Second reader.** I traced this by reading and could not refute it.

Why the two existing tests are vacuous:
- B.fs has only `open N`, and the class sits under an implicit open. `earlier_file_type` (types.rs:3206) walks only the leading ExplicitOpen contributors.
- With `!project_type_named(name)` removed, `N.Map` reads as NoMatch. Nested `module Map` is pushed to `real_nested_modules` even with a companion type, and `project_shadow_cause([N])` is None as in the passing first test.
- `module Use` has an empty enclosing namespace, so the function still declines with EarlierTypeOutsideNamespace. The tests only assert 'not an Entity', so they pass either way.

Why the reported shape reaches a wrong commit with the condition removed:
- With `open Lib` before `open N`, the walk reads past N and resolves `Lib.Map`. `earlier_file_type` returns None and the full walk commits `Lib.Map`.
- The other guards do not catch it. `project_shadow_at` needs a project auto-open module in the namespace. The assembly auto-open and unknowable-abbreviation vetoes have nothing to fire on. `in_file_type_at` only sees this file's types.
- FCS takes the later open, `N.Map`.

The product is correct today, so this is a test gap only. The commit admits the condition has no row, but its reason ('every shape I could build ... is declined first') is mistaken. The stack file requires that 'Each condition of a proof needs a row that fails when the condition is removed', and the brief requires a mutation check on each new guard.

Running the proposed test with the condition deleted would settle it finally.

## 13. The dotted-head grid never looks at what we record on the head, so a wrong head commit is pinned as a decline

R3: a test checks less than it claims. In `c276ff796`, at `crates/sema/tests/all/dotted_head_order_grid.rs:322`.

**What goes wrong.** Cell HEOm0Aq1: an opened assembly module H without Leaf, and an earlier file's [<AutoOpen>] module holding `module H` with Leaf.

FCS binds Leaf from Aq, so the head `H` is Aq's module. Our walk keeps the opened assembly module as a partial reading and applies it. That records `Resolution::Entity(Head.Opened.HEOm0Aq1)` on the head and defers only `Leaf`.

The manifest line reads `fcs=Aq ours=deferred:no-claim`, and still does at the branch head. HEIm0Ap1, HEEa0Ap1 and similar lines were the same at this commit. Go-to-definition on `H` goes to the wrong module while the grid counts the cell as declined.

**Evidence.** - `our_verdict` keeps only records with `range.end() == leaf.1`, so a record on the head segment is discarded. `fcs_provider` likewise reads only uses named Leaf.
- In assembly.rs, `assembly_path_records_from_root` pushes `Resolution::Entity(type_handle)` for the head and sets `owns_path = false` when the tail is `StaticLookup::Absent`. The walk returns that payload as the fallback, and `resolve_long_ident` calls `self.apply(recs)`.
- The commit's title says every pair of providers of a dotted head is graded, and the module doc says a commit to another provider than FCS's names its issue.

**Suggested fix.** Read our record at the head's own range as well, and report `wrong` when it names an entity of a provider other than the one FCS binds. Otherwise narrow the title and module doc to say that only the record for `Leaf` is graded.

**Second reader.** our_verdict keeps only records whose end is the end of Leaf, so a record on the head segment is never examined. In HEOm0Aq1 the opened assembly module H lacks Leaf. assembly_path_records_from_root therefore pushes Resolution::Entity(H) on the head, defers Leaf and sets owns_path to false. The walk returns that as its fallback and resolve_long_ident applies it. No decline site is recorded, which matches the pinned `deferred:no-claim`. In expression position FCS sends only the entity path of the module that resolved, which is Aq's H, so our head record is wrong. The line is `fcs=Aq ours=deferred:no-claim` at c276ff796 and at the branch head. The module doc does say FCS's column is about Leaf, but it also calls the other column 'what we answer', with `deferred` meaning a decline, and the title says every pair of providers of a dotted head is graded. A wrong commit on the head therefore passes as a decline. I read this from the code; printing resolution_at for the head range of that cell would confirm it directly.

## 14. A test's doc comment describes a stage of a plan that isn't in the repo, and gets the stage wrong

R4: tidiness. In `140252500`, at `crates/sema/tests/all/tier_order_replay.rs:63`.

**What goes wrong.** A reader of `enclosing_against_implicit_open_is_pinned_wrong` is told it is "The case the plan's first stage starts from" and is "Pinned as it is today, wrong, so the stage that fixes the order moves it". No such plan is in the repository. In the overnight plan the case belongs to stage 5 (types-own-namespace), not the first stage, and this branch parks that stage. The comment should say only what the case is and that we answer it wrongly.

**Evidence.** - tier_order_replay.rs:63-68 holds the quoted text.
- night/stacks/sema-name-order.md: stage 1 is one-list. Stage 5, types-own-namespace, has "First test. tier_order_replay, TEnNs/contributor-first".
- The branch log has `f821c9597 parked 1778 types-own-namespace`.
- AGENTS.md, "Comments": comments describe the code's current state.

**Suggested fix.** Delete "The case the plan's first stage starts from:" and "so the stage that fixes the order moves it". Keep the sentences saying what FCS binds, what we commit, and that KNOWN_DIVERGENCES records it.

**Second reader.** The quoted text is at tier_order_replay.rs:63-68 at the branch head. No plan document for 1778 exists under docs/, and issue 1778 describes a direction, not numbered stages. 'The plan's first stage' and 'the stage that fixes the order' therefore refer to something a reader cannot find. In the overnight stack file, TEnNs/contributor-first is the first test of stage 5 (types-own-namespace), which this branch parked, so 'first stage' is also wrong there. AGENTS.md and the brief ask comments to describe the code as it is now. This is a comment-only nit.

## 15. The reference ladder's doc comment narrates what the code did before this change

R4: tidiness. In `10bd37e22`, at `crates/sema/src/resolve/name_order.rs:194`.

**What goes wrong.** The comment on `written_out_ladder` opens "The ladder the prefix walks read before the contributor list existed, written out". That describes the previous version, not what the function is: the expected order, written independently of `in_order`. It also goes stale at the first deliberate change to the order, when this function has to change too and will no longer be the earlier ladder.

**Evidence.** - name_order.rs:194-198 holds the quoted text.
- AGENTS.md, "Comments": "Avoid phrasing framed as a delta from a previous version".

**Suggested fix.** Start the comment at "The expected order, written out: every `open` group latest first, ..." and drop the clause about before the list existed.

**Second reader.** name_order.rs:194 does say 'The ladder the prefix walks read before the contributor list existed, written out'. That describes the helper by an earlier version of the code, which AGENTS.md ('Comments') and the brief ('describe the code as it is now, not what changed') both rule out. The ticket did ask for a written-out copy of the ladder, but that justifies the function, not the historical wording. The rest of the comment already states the order in full, so the clause can go. This is a comment-only nit.

## 16. The may-hide-contents condition can never decide the answer, and no test holds it

R4: tidiness. In `16d46c76d`, at `crates/sema/src/assembly_env.rs:6060`.

**What goes wrong.** There is no input on which `hides` changes the outcome of a bare type path, so removing it leaves every answer the same. The commit message says that dropping it fails no test, and that whether an earlier gate already covers it was not checked. It does. The doc comment still presents it as a working part of the proof.

**Evidence.** `module_may_hide_nested_modules` (assembly_env.rs:4635) is true for two reasons, and both are covered elsewhere.

1. A dropped type in the module's owning namespace. That namespace is the contributor prefix the module is registered under. `decide_type_path` has already returned `DroppedTypeCouldRoot` at types.rs:2142, because `dropped_type_could_root_this_path` asks every contributor prefix, itself included. `earlier_file_type` is called only after that gate.
2. An unknowable pickle. ecma335_assembly.rs sets `fsharp_abbreviations_unknowable` and `fsharp_extension_index_unknowable` to `is_fsharp_assembly && !authoritative`, and `fsharp_signature_non_authoritative` to `!authoritative`. So `is_authoritative_module(child)` is already false and the child stops anyway. For a bare name, `unknowable_abbreviation_shadow_at(prefix)` in `type_position_shadow_at` would also veto at the same prefix.

For a dotted head `!bare` is already true.

**Suggested fix.** Delete `hides` and the last sentence of the doc comment. If a statement is wanted, say that dropped types and unknowable pickles are declined by `dropped_type_could_root_this_path` and `is_authoritative_module`.

**Second reader.** `hides` is redundant for every environment built from a real assembly.
- **Dropped type:** `module_may_hide_nested_modules` tests the module's owning namespace, which is the prefix the module is indexed under. `decide_type_path` calls `dropped_type_could_root_this_path` over every contributor before both `earlier_file_type` and the walk. That check covers each prefix itself, so it has already declined.
- **Unknowable pickle:** `extensions_unknowable` comes from `fsharp_abbreviations_unknowable` or `fsharp_extension_index_unknowable`. ecma335_assembly.rs sets both to `is_fsharp_assembly && !authoritative`, and sets `fsharp_signature_non_authoritative` to `!authoritative`. So `is_authoritative_module(child)` is already false and the child stops the walk without `hides`. The LSP passes the same bits through.
- **Dotted head:** `!bare` already decides it.

Only a hand-built test view that sets the extension bit alone could tell the difference. The commit admits that removing the condition fails no test, while the brief asks for a mutation check on any new guard and the stack asks for a row per condition. The doc comment presents it as a working condition. It gives no wrong answer, so it is hygiene.

## 17. Comments still describe the shape-blind veto that this commit removed for bare names

R4: tidiness. In `16d46c76d`, at `crates/sema/src/resolve/types.rs:2966`.

**What goes wrong.** A reader of `type_position_shadow_at`, the documented single definition of the type-position ladder, is told that an auto-open module's nested module vetoes a bare annotation. For `ShadowAsker::TypePath` with a one-segment name it no longer does. The test corpus says the same of its `HiddenModule` risk, and the deferral table gives the wrong count.

**Evidence.** - types.rs:2966-2975, rung 1 of the ladder: 'An in-scope assembly [<AutoOpen>] module with an accessible nested type/module of exactly the head's name ([`AssemblyEnv::auto_open_modules_in_namespace_shadow_type_named`])', then 'This arm applies at any path length. The predicate matches a nested *module* as readily as a nested type'. The body at 3035-3044 now calls `auto_open_child_may_root_type_path_at` for `TypePath`, which skips an authoritative module when `names.len() == 1`.
- tests/all/common/tier_corpus.rs:243-245, on `HiddenModule`: 'The same channel: the predicate counts public children by name and does not distinguish the two shapes.'
- tests/all/tier_order_diff.rs:488-491: 'Exactly the two off-diagonal cells of the Risk x Form square ... 40 cases.' The commit deleted the 20 bare rows. A grep finds 20 `NAME_KEYED_SHAPE_BLIND` rows left, all in the dotted cell.

**Suggested fix.** In rung 1, say that a bare type path is stopped only by a child that could bind it, and that a dotted head or a case pattern is stopped by any child of the name. Correct the `HiddenModule` comment to match. Change the table comment to 'the hidden-type, dotted-head cell ... 20 cases'.

**Second reader.** All three comments are out of date at the head of the branch.
- **Rung 1 of `type_position_shadow_at`'s doc:** it still names `auto_open_modules_in_namespace_shadow_type_named`, and says the arm applies at any path length and matches a nested module as readily as a nested type. For `ShadowAsker::TypePath` with one segment, the body calls `auto_open_child_may_root_type_path_at`, which skips an authoritative module.
- **`Risk::HiddenModule` in tier_corpus.rs:** it still says the predicate does not distinguish the two shapes, which is no longer true for a bare type path.
- **The table comment in tier_order_diff.rs:** it still says 'Exactly the two off-diagonal cells ... 40 cases', but only 20 `NAME_KEYED_SHAPE_BLIND` rows remain. The commit message says it deleted the 20 bare ones.

AGENTS.md requires comments to describe the code's current state. No behaviour is affected.

## 18. The message says 1847 probes decline with a named guard, but 1233 of them name none

R4: tidiness. In `953ffda10`, at `crates/sema/tests/all/name_env_grid.rs:365`.

**What goes wrong.** The committed name_env_grid.txt has 1233 lines ending `ours=deferred:no-claim` and 614 with a `cause@tier`. The two add up to the message's "1847 decline with a named guard". For example, `open-system/expr/AccessViolationException` has FCS binding the constructor and ours `deferred:no-claim`.

778 of the 1233 are names FCS binds in expression position, so a reader would take a large unattributed gap for guarded declines.

The message of c276ff796 makes the same claim ("807 decline with a named guard"), and 34 of those are `no-claim`.

**Evidence.** - `Some(Resolution::Deferred(_)) => deferred_verdict(rf.decline_site(range))`, and `deferred_verdict(None)` returns `deferred:no-claim`, documented as "The census did not attribute this one".
- The module doc describes the verdict as "a decline with its guard and tier" and does not mention the unattributed form.

**Suggested fix.** Correct the counts in both messages (614 named and 1233 unattributed here; 773 and 34 in c276ff796), and mention `deferred:no-claim` in the module doc.

**Second reader.** I counted the committed manifests. At 953ffda10, name_env_grid.txt has 1847 `ours=deferred` lines, of which 1233 are `deferred:no-claim`, leaving 614 that name a guard. 778 of the 1233 are expression probes where FCS binds something. The AccessViolationException example is as quoted. deferred_verdict(None) is documented as 'The census did not attribute this one', so 'decline with a named guard' is false for those lines. In c276ff796, 34 contributor-first lines are no-claim, so the 807 there is overstated in the same way. The module doc of name_env_grid.rs lists the verdict forms and leaves this one out. Only the wording is wrong.

## 19. Three test comments say an index does not list a name that it does list

R4: tidiness. In `ba7642139`, at `crates/sema/tests/all/resolve_project.rs:605`.

**What goes wrong.** In an_earlier_files_module_that_may_hold_the_name_still_stops_an_expression_path:
- "A union case it declares, which the earlier files' value index does not list"
- "An active pattern, which the value index does not list either"
- "An `extern`, which no index lists"

All three are listed, so the comments misstate which condition each row exercises. The union row passes through the same `value_exports` check as the plain-value row. The union case that index really omits (a [<RequireQualifiedAccess>] one) has no row.

**Evidence.** - `export_case` sets `qualified: Some(decl_path)`, and `FileExportIndices::derive` pushes every such item to `value_exports`.
- The `ActivePatternCase` arm also pushes to `value_exports`, with `pattern_only: true`.
- The `Extern` arm pushes its shadow path to `nested_module_paths` and marks the container hidden.

**Suggested fix.** Drop the "which ... does not list" clauses, or say which condition of the proof declines each row.

**Second reader.** All three comments are in the commit's diff and all three are false. A plain union case goes through export_case with qualified: Some(path), and derive pushes it to value_exports, where binds_along_path sees it exactly as it sees a plain value. The ActivePatternCase arm also pushes to value_exports, with pattern_only: true. The Extern arm pushes its shadow path to nested_module_paths, and it is also in member_decl_files. The commit message itself says that externs are in the shadow set binds_along_path reads, and that union and active-pattern cases are exports. The test has no row for a [<RequireQualifiedAccess>] case, which the value index really does omit. Only the comments are wrong; the rows do decline.

## 20. The claim covers every dotted head, but 18 grid cells where FCS binds the auto-open module still commit something else

R4: tidiness. In `45a3db73c`, at `crates/sema/tests/manifests/dotted_head_order_grid.txt:140`.

**What goes wrong.** HEFe1Ap1: an earlier file's `module H` in the enclosing namespace holds Leaf, and so does this file's auto-open module's nested `module H`. FCS binds the auto-open one; we commit the earlier file's. HEOc1Aq1: a class from an explicit `open` commits over an earlier file's auto-open module, because FCS reads modules before types whichever was opened later.

**Evidence.** The claim is that such a module 'answers "cannot tell" unless it provably lacks `x`', with this file's declining 'ahead of the walk'. At the head of the branch these cells, each in both reference orders, still read `fcs=Ap` or `fcs=Aq` with `wrong=#1778`: Fe1Ap1, Fe1Aq1, Fo1Ap1, Fr1Ap1, Fr1Aq1, Ma1Ap1, Mb1Ap1, Oc1Aq1, Te1Ap1, Te1Aq1, Tu1Ap1, Tu1Aq1, Ye1Ap1, Ye1Aq1, Ys1Ap1, Ys1Aq1, Yu1Ap1, Yu1Aq1. The new check runs only after the project-module, case and same-file-type commits in resolve_long_ident. The message reports the 28 lines it fixed and does not mention these.

**Suggested fix.** Narrow the claim to readings of referenced assemblies, except a type from an explicit `open`, and list the remaining cells as left out.

**Second reader.** I checked the manifest at the head. All 18 listed cells, each in both reference orders, read `fcs=Ap` or `fcs=Aq` with another provider committed and `wrong=#1778`. The claim opens with every dotted head in type or expression position and says such a module answers 'cannot tell' unless it provably lacks the next segment. The project-module, earlier-file and same-file-type branches of resolve_long_ident return before the new check. HEOc1Aq1 commits at an explicit open's reading. The detailed bullets do exclude explicit opens, and the manifest marks the cells as known wrong. But the message reports only the 28 lines it fixed and never says these remain, although the brief asks each commit to state what its claim leaves out. This is an overstated message, not a new wrong answer.

## 21. Three doc comments still describe the behaviour this commit removed or changed

R4: tidiness. In `45a3db73c`, at `crates/sema/src/resolve/types.rs:2867`.

**What goes wrong.** Someone changing project_shadow_at or the tiered walk reads that dotted heads are answered there by module name, and that the expression walk has no shadow. Neither is true at this commit.

**Evidence.** (1) project_shadow_at's doc (types.rs:2867-2893) still explains which index a dotted head is asked of and what that costs, but the body now begins `names.len() == 1 &&`. (2) resolve_assembly_path_tiered's doc (assembly.rs:1125) says 'The value path passes `|_| ShadowVeto::None`', but resolve_long_ident now passes earlier_auto_open_shadow_at. (3) fold_direct (model.rs:1931) calls project_module_simple_names 'The dotted half of the same shadow' and rests a veto's soundness on it, but that veto is deleted.

**Suggested fix.** Delete the dotted-head paragraphs from project_shadow_at's doc, and correct the other two sentences.

**Second reader.** All three are stale at the head. project_shadow_at's doc still explains that a dotted head is asked of the module index and what that costs, while the body requires `names.len() == 1`. resolve_assembly_path_tiered's doc still says the value path passes `|_| ShadowVeto::None`, but resolve_long_ident now passes a closure over earlier_auto_open_shadow_at. The comment in model.rs above `project_module_simple_names.extend` still calls it the dotted half of the same shadow and rests 'the veto's soundness' on it, but this commit deleted that half. AGENTS.md requires comments to describe the current state.

## 22. open_interpretations' doc still lists the old tiers, and 'tier 3' now means something else

R4: tidiness. In `b51c7b654`, at `crates/sema/src/resolve/lookup.rs:977`.

**What goes wrong.** The doc for the walk this commit reorders says a `global.` open 'keeps only tier 3', meaning the root. In the code, tier 3 is now the implicit opens and the root is tier 4.

**Evidence.** lookup.rs:968-979 lists alias, explicit opens, enclosing nesting, then '3. the **root** path as written', with no entry for the implicit opens. The body says 'Tier 3 — the implicit opens, latest first' (lookup.rs:1132) and 'Tier 4 — the as-written root'. decls.rs:1215 also still says a rooted open is '(tier 3 only)'.

**Suggested fix.** Add the implicit opens to the list and say 'the root' instead of 'tier 3' in both places.

**Second reader.** Confirmed by reading. The doc of open_interpretations lists alias, explicit opens, enclosing nesting, then '3. the root path as written', and says a rooted open 'keeps only tier 3'. It has no entry for the implicit opens. The body of open_tier_candidates, which that doc describes and which points back to its tier notes, now labels tier 3 as the implicit opens and tier 4 as the as-written root. The comment in decls.rs still says a rooted open is '(tier 3 only)'. The commit renumbered the tiers and left both texts behind.

