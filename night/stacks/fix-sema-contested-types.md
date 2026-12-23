# Fix what the review found in `sema-contested-types`

Stack `fix-sema-contested-types`. Branch: `claude/night/fix-sema-contested-types`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-contested-types.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-contested-types` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-contested-types
    git switch -c claude/night/fix-sema-contested-types FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-contested-types`, so the coordinator knows you have finished.

## 1. A signature's type whose own assembly is not referenced is still read as another assembly's type at that path

R2: wrong on contrived input. In `7413331dc`, at `crates/sema/src/infer/members.rs:458`.

**What goes wrong.** Home.dll has `N.Holder` with a property `Item : [Third]N.T`. Third.dll is not in the reference list, for example because of PrivateAssets or DisableTransitiveProjectReferences. Rival.dll is referenced and declares its own `N.T` with `P : string`. The source is `let f (h: N.Holder) = h.Item.P`. Only Rival's `N.T` is filed at the path, so `lookup_type_if_certain` answers it. We record `P = Rival:T.P` and `f : N.Holder -> string`, and completion after `h.Item.` lists Rival's members. FCS refuses the property's type with `impTypeRequiredUnavailable` ("The type is required here and is unavailable. You must add a reference to assembly 'Third'"). We should decline. The behaviour is older than this commit, but the commit's new comments and title say it cannot happen. The "not claimed" list covers only an unread reference, which inference's seal handles. The host never marks the env incomplete for an assembly that simply isn't referenced.

**Evidence.** The new comment at members.rs:457-463 says the type is "read only where no other type, dropped or not, could have that path". members.rs:1165-1167 says the same. `type_ref_to_ty` (member_ty.rs:51-75) matches `TypeRef::Named { namespace, name, type_args, segment_arities, .. }` and ignores `assembly`. `lookup_type_if_certain` (assembly_env.rs:3003) counts only the types the env holds. `resolve_base` (assembly_env.rs, its doc and body) already treats this exact case as unsafe for base types: "or the base's assembly is absent while a same-named type from another is present", and declines when the assembly name differs. `sole_type_referenced` also goes through the reference's scope. In lsp/src/semantic.rs, `identities_incomplete` is set only for DLLs that were unread, not built or declined. For FCS, see import.fs `ImportTypeRefData`, the `UnresolvedCcu` arm.

**Suggested fix.** Narrow the claim. Say in the two comments, the lookup's doc and the commit's "not claimed" list that a signature naming an assembly outside the reference list is not detected, and file it beside the overload gap.

**Second reader.** I traced this and found no guard. wake_member on Holder finds Item through instance_data_member. readable_member_type stops only when identities_incomplete is set, or when a unit of measure was erased. type_ref_to_ty (member_ty.rs:52-75) matches TypeRef::Named with `..`, so the reference to assembly Third is lost and only the path N.T remains. The next wake_member calls lookup_type_if_certain, which counts only types the env holds. It finds Rival's N.T alone, with matching names, and returns it, so Rival's P is recorded and typed. members_of in completion uses the same lookup. In lsp/src/semantic.rs, identities_incomplete comes from DLLs that were listed but could not be read. An assembly that was never listed does not set it, and nothing in this path compares a signature's assembly with the loaded set. In FCS, ImportTypeRefData raises impTypeRequiredUnavailable for an UnresolvedCcu, so it never binds Rival's type. The new comments ('read only where no other type, dropped or not, could have that path') are therefore false here, and the commit's 'Not claimed' list covers only an unread reference. resolve_base and the member-resolution-soundness skill both name this exact case as a trap. The behaviour is older than the commit. It needs an absent assembly plus an unrelated type at the same path, so the input is contrived and R2 is right.

## 2. No test pins that a type compiled to the name under another source name makes the path decline

R3: a test checks less than it claims. In `7413331dc`, at `crates/sema/src/infer/colliding_types_tests.rs:255`.

**What goes wrong.** In `lookup_type_if_certain`, replace `il_or_source_named(..)` with the source-name bucket `types_named(..)`. Every test still passes, but half the claim is gone: Home's `N.T` beside Rival's type compiled as `N.T` with source name `Other` answers Home's type again. That is wrong when a signature names `[Rival]N.T`, because its IL name is `T` and FCS binds Rival's type. The table cannot see this, because every signature in it names Home's `T`. The CompiledName cell therefore publishes Home's members under both orders, which the grading calls right. The commit message says "The compiled-name competitor now declines at every door where it answered", and nothing checks that.

**Evidence.** The table's test is `wrong = rf != hf || !rf.within(&alone) || !hf.within(&alone)`, so answering exactly as `alone` does under both orders passes. Only `Competitor::Module` has an extra assertion. The first commit's message agrees: "The compiled-name competitor is right at every door", when the lookup still read the source-name bucket. The other test (line 512) looks up `renamed()` on its own, never beside a plain `T`. With `types_named`, `"T"` still fails the names check and `"TImpl"` still finds nothing, so both asserts hold. The commit's mutation list covers the count, the module filter, the generic filter and the names check, but not which index is read.

**Suggested fix.** In `a_path_names_its_type_only_when_both_its_names_are_the_path`, add one assertion: a plain `T` listed with an entity named `T` whose `source_name` is `Other` looks up to `None`.

**Second reader.** The mutation survives by reading. With types_named in place of il_or_source_named, the CompiledName rival (name T, source name Other) is filed only under Other in the source-name bucket. The lookup of T then returns Home's type under both orders, which equals `alone`. The table's test is `rf != hf || !rf.within(&alone) || !hf.within(&alone)`, so that cell is not wrong. Only Competitor::Module has an extra assertion. In a_path_names_its_type_only_when_both_its_names_are_the_path, the generic case still passes. renamed() looked up as T still fails the names check, and TImpl finds nothing in the source-name bucket, so both None asserts pass. No other test calls the lookup directly, and I found no fixture that puts a type compiled to a name beside a plain type of that name. The commit says the compiled-name competitor now declines at every door where it answered, and its mutation list does not include the choice of index. So nothing pins that half of the claim.

## 3. The unread-reference control infers before the mark, and the reason its comment gives is false

R3: a test checks less than it claims. In `8c6156249`, at `crates/lsp/src/handlers/completion.rs:482`.

**What goes wrong.** The row is meant to show that `"hi".` still lists `System.String`'s members when a reference is unread. It infers against the unmarked env and marks it afterwards, whereas the host marks the env before any inference. If inference stopped recording a literal receiver's type under an incomplete env, completion would offer nothing there and this control would still pass. The comment justifies the order with "Inference publishes no type under an unread reference". That is untrue: a literal's type is published, and the receiver type completion reads is recorded too.

**Evidence.** completion.rs:482-497 calls `type_of` and then `env.mark_referenced_assemblies_incomplete()`. infer/finish.rs says of the seal "a literal's type, owing the assemblies nothing, is untouched". sema's `an_incomplete_projection_publishes_only_what_no_assemblies_would` asserts that sources such as `let s = "hi"` keep their types. `type_of` (line 415) says it gives "a receiver's `Ty` as completion reads it" but looks in `inferred.types()`. Production reads `inferred.receiver_type_at(dot)` (line 287). `infer_dot_get` calls `record_receivers` whether or not the access stands, while the `"hi"` expression node is discarded when it doesn't. That discarded node is the only reason the test needed the reordering.

**Suggested fix.** Have `type_of` read `receiver_type_at` at the dot, mark the env before inferring as the drop row does, and delete the sentence about inference publishing no type.

**Second reader.** The test calls type_of on the unmarked env and only then calls mark_referenced_assemblies_incomplete. The host marks the env while building it, before any inference. The comment's reason, 'Inference publishes no type under an unread reference', is false: finish.rs says a literal's type is untouched by the seal, and an_incomplete_projection_publishes_only_what_no_assemblies_would requires some sources to keep their types under it. For `"hi".Length`, record_member returns stands = false under an incomplete env, so infer_dot_get discards the receiver's expression node. It then calls record_receivers anyway, and finish does not seal receiver_types. Production reads receiver_type_at(dot) first, but type_of reads inferred.types(), despite its doc saying 'as completion reads it'. So the control would not notice if inference stopped recording the literal receiver under an unread reference. A search of handlers_completion.rs for 'incomplete' found nothing that covers this instead.

## 4. The FCS test for `h.Item.P` checks neither FCS's two types nor that `h.Item` was read

R3: a test checks less than it claims. In `7413331dc`, at `crates/sema/tests/all/infer_assembly_values_diff.rs:709`.

**What goes wrong.** The doc comment says FCS types the access `string` through `HolderA` and `int` through `HolderB`. The only assertion on the result is that nothing was committed at `h.Item.P`. If the annotation `Collision.HolderA` stopped resolving, or `Item` stopped being read from an F# record, inference would commit nothing for an unrelated reason and the test would pass. If the twin's `Thing.P` were changed to `string`, there would be no collision left to see and it would also pass.

**Evidence.** The body ends with `assert!(c.committed_rows.is_empty(), ..)` and nothing else about `c`. `Checked` already carries `fcs_types` (FCS's expression types by range) and `reasons` (infer_operators_diff.rs:428-449). The sibling test just above, `a_named_type_two_assemblies_declare_is_not_read`, asserts on `c.reasons` as well, to show that the ambiguous type caused the decline.

**Suggested fix.** Assert that `c.fcs_types` holds `System.String` and `System.Int32` at the two rows, and that `c.reasons` contains `Incomplete::NoSuchMember`.

**Second reader.** The test's only assertions are rows.len() == 2 and c.committed_rows.is_empty(), plus check_in's requirement that FCS reports no errors. check_in compares types only for ranges we commit, so a decline compares nothing. FCS's string and int, which the doc comment states, are never checked. If our side stopped resolving Collision.HolderA, or stopped reading Item from the record, committed_rows would still be empty and the test would pass. The same is true if the twin's Thing.P became string. Checked already carries fcs_types and reasons, and the sibling test just above asserts on c.reasons to rule out an unrelated decline. The pure Rust table shows the property door works on hand-made entities, but not on this real F# record fixture. The test did fail before the change, so it is a real regression test today, but it can become vacuous without anyone noticing.

## 5. The test module's header says the module competitor is unsealed, but the fixture seals it

R4: tidiness. In `750bc10fd`, at `crates/sema/src/infer/colliding_types_tests.rs:18`.

**What goes wrong.** The header says the contested type "differs from every competitor in each fact a door reads: the home one is a sealed class ... each competitor (the module too) unsealed and without equality". The `Competitor::Module` entity is built with `is_sealed: true`, the same flag as the home type. The Sealed/Module cell tells them apart only because `is_sealed` returns false for `EntityKind::Module` whatever the flag says. A reader relying on the header would think the flag is what differs.

**Evidence.** Lines 17-19 hold the header text. Lines 259-262 read `Competitor::Module => Some(Entity { kind: EntityKind::Module, is_sealed: true, is_no_equality: true, ..`. In infer/subsumption.rs, `EntityKind::Interface | EntityKind::Module | EntityKind::Abbreviation | EntityKind::Measure => false`.

**Suggested fix.** Drop "(the module too)" and say that the module competitor is told apart by its kind, which is never read as sealed.

**Second reader.** The mismatch is there, introduced in 750bc10fd and still at the head. The header says each competitor '(the module too)' is unsealed, while the Competitor::Module entity sets is_sealed: true, the same as the home type. The best defence is that the header speaks of facts a door reads, and subsumption::is_sealed returns false for EntityKind::Module without looking at the flag, so the door does see the module as not sealed. That keeps the table's cells valid, so no test result is wrong. But the header goes on to describe the declared entities, and on the module's flag it says the opposite of the fixture. It is only a comment fix.

