# Which extension names a file may declare: cost, damaged input, and one reader of member heads

Stack `sema-extension-names`. Branch: `claude/night/sema-extension-names`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** All five concern `resolve/extension_names.rs` and the gate that reads it. 1221 rewrites the pass that names what damaged text may declare, and the sweeps extended by 865, 864 and 863 grade that same pass. 863 reuses the harness 864 builds. 1206 generalises `head_name` from the same file.

**Watch out for:**

- sema-name-graders (issue 1778, running tonight) adds a new operation to tools/fcs-dump/Program.fs and edits tests/all/common/mod.rs. Tooling's draft stacks tooling-fcsdump-answers (1132, 1453, 1464) and tooling-fcsdump-currencies (1704) edit the `file-batch` requests in the same two files. 864 adds one request kind, so expect a small textual merge.
- sema-signature-files (issue 1783, running tonight): its stage T1 resolves constraint clauses inside `enter_typars`, which `resolve_member_binding` calls. 1206 changes only how the head is read.
- sema-enums-and-labels (issue 1783, running tonight): its last stage reads the return annotation of a member, so it may add lines to `resolve_member_binding`. Keep both.
- The constructor stages of 1782 are left for a later session. They rename `AssemblyEnv::default()` and `AssemblyEnv::from_entities`. If a test here calls either, land those stages after this stack. In the other order git reports no conflict and the test doesn't compile.

## 1. A broken declaration with no member keyword costs no name building

Issue: [1221](https://github.com/WoofWare/borzoi/issues/1221). Size S. Value: performance.

**Claim.** For a file with a parse error whose damaged regions spell no member keyword (MEMBER_KEYWORDS), computing its Damage builds no name. The Damage returned is equal to today's for every input. Regions that do spell a member keyword keep today's cost.

**First test.** crates/sema/tests/all/walk_cost_scaling.rs, which has the counting allocator and can run this on Linux: resolve `let x = a` followed by 200 repeats of `.[0]`, once clean and once with a stray ` )` at the end, and count with alloc_limit::thread_allocations. Require the damaged count to be at most twice the clean one plus a small constant. Today the damaged file should make roughly 80,000 more allocations (800 tokens at about 100 each; computed from the code and the issue's counts, not run). Beside it, in extension_names.rs's tests, keep the present single pass as a test-only reference and require equal Damage over generated damaged sources with and without member keywords, `open`, `[<`, `#` and active-pattern clips.

**Files.** `crates/sema/src/resolve/extension_names.rs`, `crates/sema/tests/all/walk_cost_scaling.rs`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-sema

**Note.** Keep one detail exactly: the loop stops at the first `#` or `[<`, so `opens` is not set by an `open` after it, and that stop makes the names unknowable whether or not a member keyword was seen. A separate first pass must stop at the same token or Damage changes. This runs on each keystroke that leaves a declaration broken. The generator needs its row in boundaries.tsv. The FCS sweep over damaged files is ignored by `cargo test`: run `bash tools/ci/corpus-sweeps.sh infer-extension-damage`, outside `nix develop`. It takes about 4 minutes on the maintainer's machine.

**What the first reader found on 1221.** The cause is visible in the code. The 4096-repeat form passes the parser's height bound (1024), so it is a recovered file, and `damage` then spells every token of the damaged declaration into two name sets, about 100 allocations a token. It throws the sets away when no member keyword was seen. The 512-repeat form parses cleanly and skips all of that, so the ratio compares two code paths and is not a superlinear walk. Root cause: crates/sema/src/resolve/extension_names.rs::damage builds the name sets in the same pass that finds out whether any member keyword is present, and discards them afterwards when none is. The attribution fits the issue's allocation counts: about 960 levels in the tree times 100 allocations times the tokens per repeat gives about 384,000 for `.[0]` (4 tokens, 410,023 measured), 288,000 for `[0]` (3 tokens, 309,205 measured), and about 20x for the two-token shapes (`?b`, ` | 0`, ` * m`). Keep one detail exactly: the loop stops at the first `#` or `[<`, so `opens` is not set by an `open` after it; a separate first pass must stop at the same token or Damage changes. This also runs on each keystroke that leaves a declaration broken, which is why it is realistic. The LSP is not touched.
- crates/sema/src/resolve/extension_names.rs:366 'names.add(unquoted, true, true);' and :367 'names.add(&compile_op_name(text), true, true);' for every token
- crates/sema/src/resolve/extension_names.rs:152 'for spelled in std::iter::once(name.to_string())' chained with four accessor prefixes, each cloned into both sets
- crates/sema/src/resolve/extension_names.rs:379 'if !declares_members && names.unknowable().is_none()' then 'names = ExtensionNames::default()'
- crates/sema/src/resolve.rs:481 'rf.surface.damage = extension_names::damage(file.syntax(), recovery);'
- crates/cst/src/parser/mod.rs:1539 'pub const MAX_TREE_HEIGHT: usize = 1024'

## 2. Renamed extensions are graded, on intact and damaged files

Issue: [865](https://github.com/WoofWare/borzoi/issues/865). Size S. Value: test gap.

**Claim.** A project extension member whose [<CompiledName>] differs from its logical name is declined under the name FCS calls it by, on intact and on damaged files. Closed set: an augmentation member and a C#-style [<Extension>] static method, each called by its logical and by its compiled name, over the grid's existing placements and the damage sweep's existing perturbations.

**First test.** In `infer_extension_scope_grid`, add two kinds beside CsStyle: `[<Extension>] type E = [<Extension; CompiledName("N")>] static member Other(x: R, i: int) = 0L`, and the reverse (logical name N, compiled name Other), each called as `recv.N(...)`. Expected from FCS: the call binds to the extension only when N is the logical name (inferred from NameResolution.fs SelectMethInfosFromExtMembers and infos.fs). Our gate should decline only the logical-N kind, so both are expected to pass; the pinned FCS_BINDS_KINDS list must gain exactly that kind. Then add the two seeds, each declaring a renamed extension and calling it by both names, and run `infer_extension_damage_sweep::` (sampled_perturbations, deleting_a_token_keeps_every_decline) and the ignored full_sweep.

**Files.** `crates/sema/tests/all/infer_extension_scope_grid.rs`, `crates/sema/tests/fixtures/ext_damage_seeds/compiled_name_augmentation.fs`, `crates/sema/tests/fixtures/ext_damage_seeds/compiled_name_csharp.fs`

**Suites.** borzoi-sema

**Note.** Test-only unless a cell disagrees with FCS, so `watch it fail` means a mutation: make the names pass record the CompiledName argument in place of the logical name, and both the grid and the new seeds must go red. Seeds are found by reading the directory. The call by the compiled name will not type-check in a seed, so put it in a binding of its own after the logical call. Keep the seeds short, because full_sweep runs every perturbation of every seed through FCS. Run full_sweep with `bash tools/ci/corpus-sweeps.sh infer-extension-damage`, outside `nix develop`.

**What the first reader found on 865.** The scope grid has the renamed augmentation member both ways, and pins that FCS binds by the logical name. Two parts of the request are still missing: no damage-sweep seed carries [<CompiledName>], and the grid has no C#-style method that does. Root cause: Missing coverage, no known product fault: crates/sema/tests/all/infer_extension_scope_grid.rs::Kind has no C#-style renamed kinds, and crates/sema/tests/fixtures/ext_damage_seeds has no renamed seed. The names pass (crates/sema/src/resolve/extension_names.rs) records logical names only, which matches FCS's lookup. Test-only unless a cell disagrees with FCS. Check that the tests can fail: make the names pass record the CompiledName argument instead of the logical name, and both the grid and the new seeds must go red. Seeds are found by reading the directory, so no list needs editing, but each clean seed must have at least one extension declaration or call graded. The call by the compiled name will not type-check in a seed, so put it in a binding of its own after the logical call. `full_sweep` runs every perturbation of every seed through FCS, so keep the seeds short. Issues 863 and 864 extend the same sweep (signature files, the next file), so the same agent could do all three.
- crates/sema/tests/all/infer_extension_scope_grid.rs:294 `Kind::CompiledNameAway` and :299 `Kind::CompiledNameTo` both emit `type {r} with`, an augmentation only
- crates/sema/tests/all/infer_extension_scope_grid.rs:678 `Kind::CompiledNameTo` is in FCS_BINDS_KINDS and CompiledNameAway is not
- `rg CompiledName crates/sema/tests/fixtures/ext_damage_seeds crates/sema/tests/all/infer_extension_damage_sweep.rs` finds nothing

## 3. A damaged earlier file's extensions still decline in the next file

Issue: [864](https://github.com/WoofWare/borzoi/issues/864). Size M. Value: test gap.

**Claim.** For every seed in tests/fixtures/ext_damage_seeds, clean and under each of the sweep's existing perturbations, placed as the first file of a two-file project whose second file is a clean reader (it opens the seed's modules or namespaces where it has any, and calls each extension the clean seed declares): wherever FCS binds a use in the second file to an extension member, our gate declines that name in that call shape there. The same holds when the pair is reached by editing the clean first file and folding with resolve_project_files_incremental, whose result also equals the cold fold.

**First test.** In infer_extension_damage_sweep, a new sampled two-file test. Smallest shape: A.fs = `module A\ntype System.String with\n    member s.Shout(i: int) = (0L\nlet mid = 1\n`, B.fs = `module B\nopen A\nlet a1 = "abc".Shout(1)\n`. If FCS's recovery keeps Shout (inferred, not run), it binds B's call with IsExtension, and extension_gate_decline on file 1 must be Some. Today's code is expected to pass. Show that the test bites by mutation: make FoldState::advance absorb the raw field `surface.extension_names` in place of the method `extension_names()`, see the new test fail, then restore. Add an anti-vacuity check that some recovered first files have a second-file call FCS binds to an extension.

**Files.** `crates/sema/tests/all/infer_extension_damage_sweep.rs`, `crates/sema/tests/all/common/mod.rs`, `tools/fcs-dump/Program.fs`

**Suites.** borzoi-sema

**Note.** Cost is the design point: `uses-census-project` starts one fcs-dump per project, which thousands of pairs cannot afford. The resident `file-batch` oracle already takes a project request (kind `types-project`), but its answer has no IsExtension: add a project-shaped census kind there that returns the census rows. common/ext_scope.rs::check_files shows how to parse and resolve a multi-file project with recovery. Don't pack many pairs into one Compile list, because damaged headers and AutoOpen modules leak between them. Report a real wrong commit with its seed; don't mask it.

Give the ignored full run a name that starts with `full_sweep`, such as `full_sweep_next_file`. The existing step `infer-extension-damage` in tools/ci/corpus-sweeps.sh filters on `infer_extension_damage_sweep::full_sweep`, so it picks the test up. A new step would need a line in ci.yml, which tonight's sessions must not edit.

**What the first reader found on 864.** FoldState::advance absorbs each earlier file's extension_names(), damage included, into the threaded set that a later file's gate reads. The only damage sweep still resolves one file on its own, and the FCS-graded multi-file extension grids use hand-written sources with no damage. The issue is therefore still an open test gap. Root cause: crates/sema/tests/all/infer_extension_damage_sweep.rs::Resolved::of and ::check: they build and grade one-file projects only, so FoldState::advance (crates/sema/src/resolve.rs), which carries a file's damage names forward, has no FCS-graded damaged input. No product defect is known. Cost is the design point. invoke_fcs_dump_census_project starts a one-shot fcs-dump per project, which thousands of pairs cannot afford. The resident `file-batch` oracle already takes a project request (kind `types-project`, used by common/mod.rs::invoke_fcs_dump_types_project_with_refs) but its types currency has no IsExtension; add a project-shaped census kind there that returns projectSymbolUseCensus rows. common/ext_scope.rs::check_files already shows how to parse and resolve a multi-file project with recovery. Don't pack many pairs into one Compile list: damaged headers and AutoOpen modules leak between them. A real wrong commit found here should be reported with its seed, not masked. Issue 863 should reuse this harness.
- crates/sema/src/resolve.rs:1819 `self.ext.absorb(&surface.extension_names());`
- crates/sema/src/resolve/model.rs:4205 `names.absorb(&damage.names);`
- crates/sema/src/infer/extension_scope.rs:91 `let mut project = resolved.preceding_extension_names().clone();`
- crates/sema/tests/all/infer_extension_damage_sweep.rs:15 `FCS checks every case alone` (Resolved::of builds a one-file project)

## 4. A damaged signature's extensions still decline in a later file

Issue: [863](https://github.com/WoofWare/borzoi/issues/863). Size M. Value: test gap.

**Claim.** For a closed set of signature/implementation seed pairs with a clean later reader file, and each of the sweep's perturbations applied to the `.fsi` alone: (1) wherever FCS binds a use in the reader to an extension member, our gate declines that name in that call shape; (2) every extension member FCS declares in the damaged signature is a name that signature's extension_names() may have. Seeds cover instance and static members, properties, operators, an active-pattern member, a C#-style [<Extension>] val and member, an AutoOpen module, and an intrinsic `with` control.

**First test.** In infer_extension_damage_sweep, a new sampled signature test. Smallest shape: A.fsi = `module A\ntype System.String with\n    member Shout: i: (int -> int64\nval mid: int\n` (a stray `(`), A.fs = the clean implementation with `member s.Shout(i: int) = 0L` and `let mid = 1`, B.fs = `module B\nopen A\nlet a1 = "abc".Shout(1)\n`. If FCS's recovery keeps Shout (inferred, not run), the gate must decline it in B and the signature's names must hold it. Today's code is expected to pass; prove the test bites by mutation: leave `rf.surface.damage` as None in signature_slot, see it fail, then restore.

**Files.** `crates/sema/tests/all/infer_extension_damage_sweep.rs`, `crates/sema/tests/fixtures/ext_damage_sig_seeds/`

**Suites.** borzoi-sema

**Note.** Needs 864's project-shaped census request and multi-file grading: if 864 was skipped, skip this too. With a clean implementation holding the same member, the reader's gate declines from the implementation's names alone, so claim (1) tests the signature only where the implementation lacks the member. Give some pairs an implementation without it, or the mutation will only be caught by claim (2). FCS may stop publishing the later file's uses when a signature is badly broken, so count how many recovered signatures still give a graded reader call and assert that it is not zero. Find the seeds' extension declarations in FCS's records for the `.fsi`, not the `.fs`. As in 864, name the ignored full run so that it starts with `full_sweep`, and run it with `bash tools/ci/corpus-sweeps.sh infer-extension-damage`, outside `nix develop`.

**What the first reader found on 863.** signature_slot sets a recovered signature's damage exactly as an implementation's is set, and advance absorbs it at the paired implementation's slot, but the damage sweep reads only `.fs` seeds. The FCS-graded signature cells in infer_extension_scope_grid are all undamaged. The issue is still an open test gap. Root cause: crates/sema/tests/all/infer_extension_damage_sweep.rs::seeds and ::Resolved::of cover implementation files only, so the bound in crates/sema/src/resolve/extension_names.rs::damage (MEMBER_KEYWORDS and the token names) is ungraded for signature text. No product defect is known. Depends on 864 only for the project-shaped census request and the multi-file grading code; without it this change has to build both. FCS may stop publishing the later file's uses when a signature is badly broken, or report the implementation as mismatched, so count how many recovered signatures still give a graded reader call and assert that it is not zero. MEMBER_KEYWORDS already has `val`, `abstract` and `member`. Find the seeds' extension declarations in FCS's records for the `.fsi` file, not the `.fs`.
- crates/sema/src/resolve.rs:1953 `rf.surface.damage = extension_names::damage(sig.syntax(), &pf.recovery);`
- crates/sema/src/resolve.rs:1816 `self.ext.absorb(&sig.extension_names());`
- crates/sema/tests/all/infer_extension_damage_sweep.rs seeds(): `.filter(|path| path.extension().is_some_and(|e| e == "fs"))`
- crates/sema/tests/all/infer_extension_scope_grid.rs:1101 `("Ext.fsi", signature.to_owned())` (clean signatures only)

## 5. Every reader of a member's head goes through the exhaustive views

Issue: [1206](https://github.com/WoofWare/borzoi/issues/1206). Size M. Value: cleanup.

**Claim.** The three member-head readers (augmentation_member_names, the instance receiver's self identifier in resolve_member_binding, and the member emit set for MemberDefn::Member and MemberDefn::GetSetMember in add_type_members) read a member head only through LongIdentPat::view and LongIdent::view, matched without a wildcard, so a new child kind is a compile error at each. No answer changes on a file that parses cleanly.

**First test.** In crates/corpus-diff/tests/project_resolution/walk_audit_grid.rs, beside the_member_head_reader_reads_no_node_it_did_not_view: expose the shared head reader these three sites will use through borzoi_sema::test_support (walk-audit feature) and run it under accessor_trace::audit on `member s.A = 1`. Wrapping today's code, seen.unaccounted() holds the LONG_IDENT_PAT, whose children are read raw with no view; it must be empty. Pin the result for each head in that test's table. No reference tool is needed, since no answer is meant to move.

**Files.** `crates/sema/src/resolve/contributors.rs`, `crates/sema/src/resolve/types.rs`, `crates/sema/src/resolve/extension_names.rs`, `crates/sema/src/test_support.rs`, `crates/corpus-diff/tests/project_resolution/walk_audit_grid.rs`

**Suites.** borzoi-sema, borzoi-corpus-diff

**Note.** Don't just call `head_name`: it returns Unnamed for a named-field group, and the audit table shows `static member (+) (a = b) = 0` reaches that. The three readers name such a member today, so calling it would turn answers into declines. Write one shared reader that returns the receiver token, the name token, the segment count and whether the name is an active pattern, and let each site decide. The self-identifier site needs the receiver even when the name is an active pattern (`member x.(|Hit|)`). In augmentation_member_names the GetSetMember arm has no active-pattern check and reads g.name(), which is only the receiver for `x.(|A|_|)`: the shared reader should settle that arm too. Certify with unchanged sema manifests. Several are read only by ignored sweeps, so also run `bash tools/ci/corpus-sweeps.sh resolve-corpus infer-corpus-diff infer-corpus-dump`, outside `nix develop`.

**What the first reader found on 1206.** The blocker is gone: #1161 is closed and its exhaustive views are in main, used by extension_names::head_name. The three readers the issue names still probe for ActivePatName with a deny-list and then take idents().last(). The issue's census says no clean corpus file reaches the gap, so this is hardening and not a wrong answer. Root cause: crates/sema/src/resolve/contributors.rs::augmentation_member_names, crates/sema/src/resolve/types.rs::resolve_member_binding and the member emit walk in types.rs around line 4560 each filter raw syntax().children() for the one kind known to rename a member, and so accept any other child silently. Don't just call head_name: it returns Unnamed for a named-field group, and the audit table shows `static member (+) (a = b) = 0` reaches that. The three readers name such a member today, so calling head_name would turn answers into declines. Write one shared reader that returns the receiver token, the name token, the segment count and whether the name is an active pattern, and let each site decide. The self-identifier site needs the receiver even when the name is an active pattern (`member x.(|Hit|)`). In augmentation_member_names the GetSetMember arm has no active-pattern check at all and reads g.name(), which is only the receiver for `x.(|A|_|)`; the shared reader should settle that arm as well. Certify with unchanged sema manifests. #1778 may later rework contributors.rs, but nothing in it replaces reading a member head.
- crates/sema/src/resolve/contributors.rs:188: .any(|c| ActivePatName::can_cast(c.kind())) =>
- crates/sema/src/resolve/types.rs:1515: .any(|c| ActivePatName::can_cast(c.kind())); (self identifier, resolve_member_binding)
- crates/sema/src/resolve/types.rs:4586 and 4605: .any(|c| ActivePatName::can_cast(c.kind())) (member emit set)
- crates/sema/src/resolve/extension_names.rs:583: fn head_name(l: &borzoi_cst::syntax::LongIdentPat) -> MemberHead, matched without a wildcard
- commits 91bca3f66 (#1210) and d1dadc4fc (#1222): the views and the walk audit
