# Fix what the review found in `assembly-projection-and-readers`

Stack `fix-assembly-projection-and-readers`. Branch: `claude/night/fix-assembly-projection-and-readers`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/assembly-projection-and-readers.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/assembly-projection-and-readers` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/assembly-projection-and-readers
    git switch -c claude/night/fix-assembly-projection-and-readers FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of assembly-projection-and-readers`, so the coordinator knows you have finished.

## 1. A document-name part index of 0 is answered as empty without reading the heap, where System.Reflection.Metadata reads the blob at offset 0

R2: wrong on contrived input. In `6767b63f7`, at `crates/assembly/src/pdb/metadata.rs:551`.

**What goes wrong.** Take a `#Blob` heap `[03 's' 'r' 'c' 02 2F 00]` and a Document row whose Name is 4, so the name blob is `[2F 00]`: separator `/`, one part, index 0. `decode_document_name` returns Ok(""). System.Reflection.Metadata returns "src", because `ReadBlobHandle` gives offset 0 and `GetMemoryBlock` peeks the length at heap offset 0, which is 3. The commit claims that for every document-name blob the decoder returns what SRM returns or refuses, and here it does neither. The heap is malformed, since II.24.2.4 wants its first byte to be 0, but neither `PortablePdb::read` nor SRM's `BlobHeap` constructor checks that.

**Evidence.** metadata.rs:551 is `if idx != 0 { let part = blob_at(blobs, idx)...`, so index 0 never looks at `blobs`. In SRM, `BlobHeap.GetDocumentName` does `var partReader = GetBlobReader(blobReader.ReadBlobHandle());`. `ReadBlobHandle` is `BlobHandle.FromOffset(ReadCompressedInteger())`, and `GetMemoryBlock` calls `Block.PeekHeapValueOffsetAndSize(handle.GetHeapOffset(), ...)` with no nil check. The grid can't see the difference: `model_name` has the same `if index != 0` shortcut, and the only altered heap is `odd[0] = 0xE0` (line 1253), a reserved lead byte that SRM also reads as empty.

**Suggested fix.** Delete the `if idx != 0` special case so index 0 goes through `blob_at` like any other. A heap starting with 0 still gives the empty part, and one with a reserved lead is then refused, so the two tests that set `heap[0] = 0xE0` would expect a refusal. Alternatively, narrow the claim and the doc comment to heaps whose first byte is 0.

**Second reader.** I could not refute this. `PortablePdb::read` takes the `#Blob` region without checking its first byte. With heap `[03 's' 'r' 'c' 02 2F 00]` and Name 4, `blob_at` yields `[2F 00]`. `decode_document_name` then skips the lookup because `idx != 0` is false, and returns Ok(""). In System.Reflection.Metadata (local dotnet-runtime; `GetDocumentName` is the same at tag v10.0.0), `GetDocumentName` calls `GetBlobReader(blobReader.ReadBlobHandle())`. `FromOffset(0)` is not virtual, and `GetMemoryBlock` has no nil check. `PeekHeapValueOffsetAndSize(0)` reads length 3, so the reference returns "src". Neither the `BlobHeap` constructor nor `MetadataReader`, where it builds the heap, checks byte 0. The commit claims that for every document-name blob the decoder returns what the reference returns or refuses, and this does neither. The grid cannot see it: `model_name` has the same `index != 0` shortcut, and its only altered heap starts 0xE0, which the reference also reads as empty. The input is a malformed heap, so R2 is right.

## 2. The memory bound in the message is false: MethodImpl rows × accessor owners can cost nothing against the budget

R4: tidiness. In `6222e8437`, at `crates/assembly/src/reader/members.rs:698`.

**What goes wrong.** Contrived metadata, about 40 KB. Interface I has one getter whose Name is #Strings offset 0 ("") and whose Signature is #Blob offset 0 (empty). I also has 2,000 Property rows with Name 0, each with a MethodSemantics row naming that getter. Class C implements I and has one virtual method, and 2,000 MethodImpl rows (C, that method, the getter).

For each row, `resolve_method_decl` charges 0 for the name, 0 for the signature and 0 for each owner's name. The parent is a bare TypeDef token, so it also charges 0, and `per_copy` is 0. The loop then pushes 2,000 `InterfaceMemberImpl` values per row: 4 million entries of a couple of hundred bytes each (my estimate from the struct, not measured), so the better part of 1 GB. The budget never moves and the parse is not refused.

This growth was there before the commit. But the message says that, since a decoded signature takes about 170 bytes of model per blob byte, 'the memory bound is that multiple of the budget'. Its list of what stays open under #1340 does not include this case. The `class_decl_context` bullet has a similar gap: it speaks of 'a few charged bytes', but interfaces named by bare TypeRef tokens charge nothing. K classes with a MethodImpl that share a base with N such InterfaceImpl rows hold K×N entries in `expanded` for free.

**Evidence.** members.rs:637 `let charged_before = md.charged_bytes();` and :653 `let per_copy = md.charged_bytes() - charged_before;`. In the ImplementedInterface arm: `for (i, decl_semantics) in classification.into_semantics().into_iter().enumerate() { if i > 0 { md.charge(per_copy)?; } m.implements.push(InterfaceMemberImpl { ... }) }`.

`of_local` charges only `name.len()` per owner. `owned_string` charges `s.len()` and `charged_blob` charges `b.len()`, so both are 0 at offset 0. `decode_type_def_or_ref` charges only in the TypeSpec branch. An empty signature decodes to `Err(SigError::Truncated)`, which is stored and does not abort the parse. `accessor_owners` returns every property whose getter is the method, and its doc says hand-emitted IL may attach one method to several owners.

**Suggested fix.** Narrow the message. Say the 170x figure is for decoded signatures only, and add to the left-out list the fixed-size entries built per (MethodImpl row, owner) and per (implementing class, interface), which cost no heap bytes. If the first should be bounded instead, charge `per_copy + size_of::<InterfaceMemberImpl>()` for each extra entry; the message says real compilers give an accessor one owner, so real files should not be affected.

**Second reader.** The scenario traces through. In resolve_method_decl's MethodDef arm, row.string(3) and row.blob(4) at offset 0 charge 0, of_local charges name.len() = 0 per owner, and decode_type_def_or_ref charges only in its TypeSpec branch. So per_copy is 0 and md.charge(0) never refuses. An empty signature decodes to a stored Err(Truncated), which aborts nothing. accessor_owners returns every property naming the getter, repeated MethodImpl rows are not deduplicated, and the declaration parent I is a direct InterfaceImpl. That gives rows x owners entries for no charge. No guard elsewhere stops it. The class_decl_context part is also right: bare tokens charge nothing, and `expanded` keeps one context per implementing class. So the message's 'the memory bound is that multiple of the budget' is false, and its left-out list misses this case. The label should be R4, not R2. The actual claim (bytes copied or decoded out of the heaps and resources) still holds, since zero bytes are copied here. The message also says the budget does not count the memory the parse builds. The growth predates the commit, no answer is wrong, and the main fix is wording in the commit message. The 1 GB figure is the reporter's estimate; I did not measure it.

## 3. Reader docs still say the parse fails only on malformed structure

R4: tidiness. In `6222e8437`, at `crates/assembly/src/reader/image.rs:9`.

**What goes wrong.** A structurally valid assembly with 256 ManifestResource rows naming one 16 KiB resource is now refused with `CopyBudgetExceeded`; that is the new test's `ManifestResource.Data` shape. The docs of the entry point and of both walk modules still promise that this can't happen. A reader who relies on them would take any `Err` from `parse` as proof that the file is corrupt.

**Evidence.** image.rs:9-12: 'It is **total over structurally-valid metadata**: it fails only when the PE/CLI/metadata structure itself is malformed (the structural [`Error`] variants).' The same claim is at typedefs.rs:9 ('It is total over structurally-valid metadata: it fails only on a structural ...') and members.rs:20 ('It is total over structurally-valid metadata: per-item signature failures are ...'). The commit adds `Error::CopyBudgetExceeded`, returned by `MetadataFile::charge` on all of these paths, and updates only the doc of `decode_type_def_or_ref`.

**Suggested fix.** In image.rs, add that the parse also refuses an image that spends its copy budget (`Error::CopyBudgetExceeded`). In typedefs.rs and members.rs, add 'within the parse's copy budget' to the sentence.

**Second reader.** The commit adds Error::CopyBudgetExceeded, raised by MetadataFile::charge on a structurally valid image (256 ManifestResource rows naming one resource). image.rs:9-12 still says parse 'fails only when the PE/CLI/metadata structure itself is malformed'. typedefs.rs:9 and members.rs:20 still make the same 'total over structurally-valid metadata' claim. The new variant's own doc in mod.rs is accurate, but nothing in those three module docs mentions it. In mitigation, image.rs was already loose, because UnsupportedResourceImplementation and UnsupportedTableStream also refuse valid files. No behaviour is wrong; this is stale documentation only.

## 4. A property's signature blob is decoded twice and charged once

R4: tidiness. In `6222e8437`, at `crates/assembly/src/reader/members.rs:1839`.

**What goes wrong.** Many Property rows share one PropertySig whose type is a large GENERICINST with no index parameters. Each row decodes the whole blob twice: once in `decode_property_sig`, and again in `decode_property_index_params`, which decodes the type and discards it. The budget is charged one blob length. The parse can therefore decode nearly twice `copy_budget(len)` bytes before it refuses. The message says the parse 'copies or decodes at most' the budget and that signature blobs are 'charged their blob length each time a row decodes one'. The doc of `Image::charged_bytes`, which the census prints, says it is how many bytes the parse copied or decoded.

**Evidence.** members.rs:1839-1842: `let blob = row.blob(2)?; // Type`, `let signature = decode_property_sig(blob, image_tables);`, `let index_parameters = decode_property_index_params(blob, image_tables);`. In signature.rs, `decode_property_sig` ends with `decode(&mut c, tables, 0)` on the type, and `decode_property_index_params` runs `decode(&mut c, tables, 0)?;` on the same type before it reads the parameters. By contrast, `local_method_by_name_and_sig` charges both blobs that it decodes.

**Suggested fix.** Say in the message that a Property row is charged its blob once although the type in it is decoded twice, so decoding is bounded by twice the budget on that channel. Or have one function decode the type and the index parameters in a single pass.

**Second reader.** build_property calls row.blob(2) once, which charges one blob length. It then passes the blob to decode_property_sig, which decodes the type, and to decode_property_index_params, which decodes the same type again and discards it before reading the parameters. So bytes decoded can approach twice the bytes charged on this channel. That contradicts 'copies or decodes at most copy_budget(len)' and the doc of Image::charged_bytes ('How many bytes the parse copied or decoded ... all charged'). The message's phrase 'charged their blob length each time a row decodes one' could be read as once per row, but the headline bound is still off by up to a factor of two here. local_method_by_name_and_sig does charge both blobs it decodes. The effect is a constant factor, the second decode is dropped at once, and no answer changes, so it is hygiene.

## 5. Emitter comment says a field's constant is read at projection, but nothing reads it

R4: tidiness. In `6222e8437`, at `crates/assembly/tests/fixtures/assembly/MetadataEmitter/Program.cs:3320`.

**What goes wrong.** The comment explains why the `Constant.Value` shape uses parameters: 'The parse reads the constants of parameters (a field's is read when it is projected).' No code reads a field's constant, at parse or at projection. The comment suggests an uncharged copy of `Constant.Value` in the later walk, which the message leaves open under #1340, and there is none.

**Evidence.** `read_constant_values` has one caller, members.rs:456, `read_constant_values(tables, table::PARAM)?`, and it skips rows whose parent is in another table (`if parent.table == parent_table`). The reader's `Field` struct (model.rs) has no constant, only `is_literal`. `Image` 'borrows nothing of the input buffer' (image.rs), so the projector has no heap left to read a field's constant from.

**Suggested fix.** Change the comment to 'The parse reads the constants of parameters only; a field's is not read.'

**Second reader.** read_constant_values is the only non-test code that reads the CONSTANT table's rows. Its one call is read_constant_values(tables, table::PARAM), and it skips rows whose parent is in another table. The reader's Field has only is_literal, which build_field takes from the flags, and the projector copies f.is_literal. Image keeps no heap or table bytes, so projection could not read a field's constant later. The fixture comment '(a field's is read when it is projected)' is therefore false. It is a comment in a test fixture only, and the shape's choice of parameters is still right.

## 6. The new divergence text says name resolution declines on a disagreeing group's methods, but a renamed `let` in such a group is listed only under its compiled name, so its F# name falls through to an earlier open

R4: tidiness. In `5f790864d`, at `docs/fcs-divergences.md:844`.

**What goes wrong.** A referenced assembly has `module Low = let foo (a: int) (b: int) = a` and `module High`, which holds `[<CompiledName("String.Foo")>] let foo (a: int) (b: int) = a + b` beside `type System.String with member x.Foo(n: int) = n`. The user writes `open Low`, `open High`, `foo 1 2`. High's two vals share the compiled name `String.Foo` and IL arity 2, and disagree on being an extension. They also disagree on source name (`foo` against `Foo`), so both methods get `source_name = None` and High's open lists only `String.Foo`. No skip is recorded, so nothing marks High as possibly holding `foo`, and the name resolves to `Low.foo`. FCS binds `High.foo`, the later open. The wrong answer predates the commit and `Possible` doesn't change it. But the added sentence says resolution declines here, and the commit's third left-out bullet mentions only the extension being missed by `augmentation_member_names`. This was read from the code, not run.

**Evidence.** fsharp_pickle_merge.rs:1870 sets `g.source_name = None` when the group's vals differ, and line 2075 stamps `m.source_name = facts.source_name.clone().flatten()` without recording a skip. In sema's assembly_env.rs, `member_name` is `m.source_name.as_deref().unwrap_or(&m.name)`, and `open_static_entries` lists members by that name alone. `fold_container_into` sets residue only for an unknowable extension index or non-empty `skipped_members`, and neither holds here. The new doc text reads: "marks each method the group claims `Augmentation::Possible`, so name resolution declines on it rather than committing to a module function FCS may hide (#1406)".

**Suggested fix.** Narrow the sentence: the methods read `Possible` under their compiled name, and when the vals' source names differ, the `let`'s own F# name is not listed, so an earlier open can still answer it. Say the same in the commit's left-out list, so #1406 stays open for it.

**Second reader.** The trace holds. Both vals have il name `String.Foo` and shape Function(2). Their source names are Some("foo") and None or Some("Foo"), so the group's `source_name` becomes None and `m.source_name` is stamped None. Both methods are claimed, so no skip is recorded. In sema, `member_name` then gives `String.Foo`, and `open_static_entries` lists only that. `fold_container_into` sets no residue: the extension index is known and `skipped_members` is empty. `assembly_fold_group` finds nothing else to demote on, so `foo` from the earlier `open Low` is not shadowed and is committed. FCS adds High's non-member val `foo` later, so it binds High.foo. The doc paragraph names exactly this group (a `let` with `[<CompiledName>]` beside an extension) and says resolution declines. The `Possible` doc comment also says the name stays in scope and still shadows, which is false for this `let`. The left-out list mentions only the renamed extension. Read literally, the sentence is about the method itself, which is indeed never committed to, but it presents an unsound residual as a decline. I changed the label to R4 because the commit neither introduces nor alters the wrong answer; its own defect is the overclaiming text. The underlying wrong answer is contrived, predates the commit, and should stay recorded under #1406. A sema test with this two-module fixture would confirm the behaviour.

## 7. `decode_document_name`'s doc comment says System.Reflection.Metadata refuses a part that is no blob of the heap, but it reads some of those as empty

R4: tidiness. In `6767b63f7`, at `crates/assembly/src/pdb/metadata.rs:532`.

**What goes wrong.** With `blob_heap()` (27 bytes) and the name blob `[2F 1B]`, the part index is 27, exactly the heap's end. We refuse. System.Reflection.Metadata returns "", because a length it can't read there gives a zero-size block. The same goes for a part whose length prefix is cut short or has a reserved lead byte. Refusing is allowed, but the comment lists it among the cases where the reference refuses.

**Evidence.** The comment at lines 532-535 reads "Refused where `System.Reflection.Metadata`'s `BlobHeap.GetDocumentName` refuses — an empty blob (no separator), a separator past 0x7F, a part that is no compressed integer or no blob of the heap". In SRM, `MemoryBlock.PeekHeapValueOffsetAndSize` sets `offset = 0; size = 0; return false` for an invalid length, and `BlobHeap.GetMemoryBlock` ignores the return value. The same commit says so in `model_name`'s comment ("the reference reads one whose length prefix is cut short, reserved or at the heap's end as empty") and in its message under "Declines beyond the reference".

**Suggested fix.** Move "no blob of the heap" out of the list of the reference's refusals, and say that we decline any part whose blob is unreadable, some of which the reference reads as empty.

**Second reader.** The comment is inaccurate. `blob_heap()` is 1+4+12+10 = 27 bytes, so index 27 is exactly its end. `blob_at` gets an empty slice, fails to read a length, and we refuse. In System.Reflection.Metadata, `PeekCompressedInteger(27)` passes `CheckBounds(27, 0)`, sees limit 0 and returns InvalidCompressedInteger. `PeekHeapValueOffsetAndSize` then sets offset and size to 0, and `GetMemoryBlock` ignores the false result, so the part reads as "". A cut-short or reserved length prefix goes the same way. The doc comment lists "no blob of the heap" among the cases where the reference refuses. That is true only for an index past the end or a length that overruns the heap. The commit message and `model_name`'s comment both state the correct behaviour, so the function's comment contradicts them. The refusal itself is allowed, so this is comment hygiene only.

## 8. The divergence entry that lists the shapes undecidable from IL still says there are two, and leaves out the renamed method this commit adds

R4: tidiness. In `923f1bdea`, at `docs/fcs-divergences.md:315`.

**What goes wrong.** A reader looks up which referenced members enter scope but resolve to nothing. The "Extension-member exclusion carries its uncertainty" entry says two shapes are undecidable, and for an image whose pickle does not decode it names only the dotted IL name as `Augmentation::Possible`. After this commit a `[<CompiledName>]`-renamed module method with no dot in its IL name, such as `RenamedAugCompiled`, is `Possible` on such an image as well.

**Evidence.** docs/fcs-divergences.md:315-321 reads "Two shapes are **undecidable from IL alone** ... an image whose pickle does not decode: fsc mangles an augmentation to `Type.Member`, but `[<CompiledName("A.B")>]` on an ordinary `let` is legal and yields the same IL name (`Augmentation::Possible`)". The commit's only edit to this file is the later paragraph at about line 832. The new arm in ecma335_assembly.rs is `_ if projected.source_name.is_some() => { projected.augmentation = Augmentation::Possible; }`.

**Suggested fix.** Add the renamed method to the first bullet: on an image whose pickle is not usable, a `[<CompiledName>]` rename removes the mangling, so a renamed augmentation and a renamed `let` look the same.

**Second reader.** The entry at docs/fcs-divergences.md:315-321 still says "Two shapes are undecidable from IL alone". For an image whose pickle does not decode, it names only the dotted IL name as `Augmentation::Possible`. The commit's new arm in `project_fsharp_members` (`_ if projected.source_name.is_some()`) also gives `Possible` to a renamed method with no dots. `extension_kind` and `open_static_entries` then treat it the same way: in scope, resolving to nothing. The commit updated only the later paragraph around line 832, so the entry that enumerates these shapes is now incomplete, and nothing in it points to the other paragraph. It is documentation only; the behaviour is a sound decline.

