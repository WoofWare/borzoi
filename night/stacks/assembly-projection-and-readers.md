# borzoi-assembly stops guessing: extension members, PDB blobs, heap copies

Stack `assembly-projection-and-readers`. Branch: `claude/night/assembly-projection-and-readers`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** 1406 and 52 are two places that record `Augmentation::No` without knowing it, and both change the same doc comment on `Augmentation::Possible` and the same paragraph of docs/fcs-divergences.md. 1728 and 1340 are the crate's other two tickets. They share no function with the rest, and one session can work through the crate with one set of suites.

**Watch out for:**

- Stack sema-open-contents (998) edits `apply_union_cases` in fsharp_pickle_merge.rs and `UnionCases` in model.rs: other functions of the same files.
- Stack sema-comparator (1367) reads `Augmentation`: a member that becomes `Possible` is refused there, which is the intended direction.
- The constructor stages of 1782 are left for a later session. They rename `AssemblyEnv::from_entities`. If 52's sema test calls it, land those stages after this stack. In the other order git reports no conflict and the test doesn't compile.

## 1. A module method whose vals disagree on being an extension is marked as possibly one

Issue: [1406](https://github.com/WoofWare/borzoi/issues/1406). Size S. Value: wrong answer contrived.

**Claim.** Every module method claimed by a group of pickled vals that disagree on being an F# extension reads Augmentation::Possible, never No. Groups whose vals agree keep Certain or No as today.

**First test.** Pure Rust, in the unit tests of crates/assembly/src/fsharp_pickle_merge.rs, beside member_list_underflags_same_arity_in_module_collision: call run_in_module_collision(&[1, 1], &[1, 1], [2, 2]), which builds an instance extension and a plain `let` that both compile to `Counter.Tripled` with two parameters. Today both methods read Augmentation::No; assert both read Augmentation::Possible. FCS keeps one as an extension member and one as a module function (from the pickle's IsExtensionMember bit and the issue, not from a run). Also assert that the arity-separated case, run_in_module_collision(&[1, 0], &[1, 1], [1, 2]), still reads Certain and No.

**Files.** `crates/assembly/src/fsharp_pickle_merge.rs`, `crates/assembly/src/model.rs`, `docs/fcs-divergences.md`

**Suites.** borzoi-assembly, borzoi-sema

**Note.** `GroupFacts::fsharp_extension` is None for a disagreeing group and the stamp acts only on Some(true). `Possible` is documented as arising only when the pickle did not decode: widen that comment, and correct the `exact per projected member` comment near line 611. Leave is_extension_method alone: the existing test pins it false. Outside the claim, so keep the issue open for it: an extension hidden by a signature file is a non-public method no val claims, kept by the leftover loop with No. `module_suffix_name_grid`, cited in the issue, is not on main.

**What the first reader found on 1406.** When the vals sharing a compiled name and IL arity disagree on whether they are extensions, the group's fact becomes None and the code only acts on Some(true), so every method it claims keeps the default Augmentation::No. That states 'not an augmentation' about a method that may be one, and consumers that skip No (augmentation_member_names, extension_custom_operations) then miss the extension. Root cause: crates/assembly/src/fsharp_pickle_merge.rs::rebuild_module_member_list: GroupFacts::fsharp_extension is None for a disagreeing group, and the stamp treats None like Some(false), leaving the projector's default Augmentation::No. Possible is documented as arising only when the pickle did not decode, so widen that comment, and correct the `exact per projected member` comment at fsharp_pickle_merge.rs:611. Leave is_extension_method alone: the existing test pins it false. Consumers already treat Possible as uncertain, so the quoted function beside the extension also declines; the issue says it declines today anyway.

Two things sit outside the claim. (1) The issue's second instance, an extension hidden by a signature file, is a non-public method no val claims, kept by the leftover loop at the end of rebuild_module_member_list with No. Marking dotted leftovers Possible would cover it, but may move manifests, so do it separately or keep the issue open for it. (2) A conflicted group also loses source_name, so augmentation_member_names sees only the IL name's segments; an extension renamed by CompiledName is still missed there unless it also reads extension_member_names and static_extension_member_names.

The test the issue cites, module_suffix_name_grid, is not on main; it is in draft PR 1421 (issue 1002), whose `#1406` manifest lines would need re-checking. That PR is not needed for this fix. Issue 1367 is related but is about the comparator, not the projection.
- crates/assembly/src/fsharp_pickle_merge.rs:2127: if facts.fsharp_extension == Some(true) {
- crates/assembly/src/fsharp_pickle_merge.rs:7026: fn member_list_underflags_same_arity_in_module_collision()
- crates/assembly/src/model.rs:1333: /// Not an augmentation: an ordinary module `let`, or any member of a
- crates/sema/src/assembly_env.rs:2909: if m.augmentation == Augmentation::No {
- crates/sema/src/resolve/lookup.rs:417: let assembly = self.assemblies.augmentation_member_names();

## 2. Without a usable pickle, a renamed module method may be an extension

Issue: [52](https://github.com/WoofWare/borzoi/issues/52). Size S. Value: wrong answer contrived.

**Claim.** On an F# image whose pickle is not authoritative (FSharpReading::Heuristic), a module method that carries a CompilationSourceNameAttribute, meaning a [<CompiledName>] renamed it, is projected as Augmentation::Possible, so name resolution declines on it. Images with a usable pickle, images FCS reads through IL, and methods without the attribute are unchanged.

**First test.** In the unit tests of crates/assembly/src/ecma335_assembly.rs, beside fsharp_core_with_unreadable_pickle_keeps_extensions_unknowable: parse MiniLibFs.dll, set view.identity.name to "FSharp.Core" so its pickle can't be found, enumerate, and look at module Suffixed's method Make (source name `create`). Today its augmentation is No; it must be Possible. As shipped, with the pickle readable, it must stay No. Then the end-to-end case in sema: the autoopen_env fixture read the same way, with `open Demo.TierLow`, `open Demo.TierHigh`, `M.RenamedAug "s"`. By reading the code we commit TierHigh's extension; FCS, which reads the pickle, binds TierLow's (the existing cell `tiered qualified / renamed augmentation` pins FCS's answer for the same source).

**Files.** `crates/assembly/src/ecma335_assembly.rs`, `crates/assembly/src/model.rs`, `crates/sema/tests/all/extension_visibility_matrix.rs`, `docs/fcs-divergences.md`, `docs/fsharp-core-autoopen-resolution-plan.md`

**Suites.** borzoi-assembly, borzoi-sema

**Note.** The fixture DLL is built with dotnet build. Cost: on such an image every renamed module function declines in place of resolving, which is the right way round. Only the method loop of `project_fsharp_members` needs the change: F# extension properties compile to static get_X methods, not IL properties. Leave is_extension_method alone, since it feeds the overload gate, which already declines when the extension index is unread. For the sema case, check that the way the env is built lets a test rename the assembly's identity; if not, set the entity's fields by hand, as an_undecidable_dotted_module_member_defers_rather_than_hides_or_resolves does.

**What the first reader found on 52.** When an F# image's signature pickle can't be used, the projection flags an extension member only if its IL name has one or two dots. A [<CompiledName>]-renamed extension has none, so it reads Augmentation::No, and a qualified path commits to it. FCS reads the pickle and hides the member, so where a lower-priority open has the same path we name the wrong target. Root cause: crates/assembly/src/ecma335_assembly.rs::project_fsharp_members: the fallback treats a dot in the IL name as the only sign of a possible extension. A rename removes the dot. IL cannot tell a renamed extension from a renamed let, so No is a guess there. The first test is Rust, but its fixture DLL is built with dotnet build. Cost: on such an image every renamed module function (List.map is one, if FSharp.Core were the image) declines instead of resolving. That is the right way round under ruling 1, and projection_skip_sweep.rs shows which real assemblies take this path; I did not see one named. Only the method loop needs the change: F# extension properties compile to static get_X methods, not IL properties (IlxGen.fs:10477). Leave is_extension_method alone, since it feeds the overload gate, which already declines when the extension index is unread. #1406 is the neighbouring gap on images with a readable pickle and needs its own fix. For the sema case, check that the way the env is built lets a test rename the assembly's identity; if not, set the entity's fields by hand as an_undecidable_dotted_module_member_defers_rather_than_hides_or_resolves does.
- crates/assembly/src/ecma335_assembly.rs:3904: if in_module && il_heuristic { match m.name.matches('.').count() { 1 => ..., 2 => ..., _ => {} } }
- crates/sema/src/assembly_env.rs, static_lookup: (Some((idx, Presence::Present)), None) => StaticLookup::Resolved(..), with no check that the pickle was unreadable
- crates/sema/tests/fixtures/autoopen_env/Fixture.fs:480-484: the IL name loses the mangling, so the projector's dot-name fallback cannot see it, only the pickle can
- docs/fsharp-core-autoopen-resolution-plan.md:215-217: heuristic, which misses a [<CompiledName>]-renamed augmentation
- fsharp src/Compiler/CodeGen/IlxGen.fs:10397-10399: a CompiledName value gets CompilationSourceNameAttribute with its LogicalName

## 3. Malformed PDB document names and sequence points are refused as System.Reflection.Metadata refuses them

Issue: [1728](https://github.com/WoofWare/borzoi/issues/1728). Size M. Value: wrong answer contrived.

**Claim.** For every document-name blob and every sequence-points blob, decode_document_name and decode_first_sequence_point (up to the first visible point) either return what System.Reflection.Metadata returns or refuse. New refusals: an empty name blob; a separator past 0x7F; a part that is not UTF-8 on its own; a document row id of 0 or above 0xFFFFFF, when it is read; a blob with no record or one ending after a document record; an accumulated IL offset that overflows i32; a start column above 0xFFFF; an end line outside 0..0xFEEFEE; an end column outside 0..0xFFFF.

**First test.** Pure Rust, in mod tests of crates/assembly/src/pdb/metadata.rs. decode_document_name(&blob_heap(), &name_blob(0xFF, &[1])) returns Ok("src") today; System.Reflection.Metadata throws `Invalid document name.` (probed in the issue, and confirmed in BlobHeap.GetDocumentName). Second: decode_first_sequence_point(&[0, 0, 0,0,0, 0,1, 3,0,10,42,7], 0, 8) returns Some(document 1, line 42, column 7) today; the reference throws `Invalid handle.` Then widen model_name and SpWire to take the excluded inputs, delete Want::NoneOrRefused, and change empty_name_blob_is_empty_string and no_records_or_all_hidden_is_none to expect refusals.

**Files.** `crates/assembly/src/pdb/metadata.rs`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-assembly

**Note.** Three points the issue lacks: AddColumns refuses an end column >= 0xFFFF, not only 0x10000; AddOffsets refuses an accumulated IL offset that overflows int, which hidden points with large deltas can reach; ReadDocumentHandle also refuses a row id above 0xFFFFFF. A row past the table is our own decline and stays. Keep a lone separator with no parts as the empty string, because the reference answers that. Real compilers don't write these blobs, so the tests in pdb_fsharp_core.rs should not move. The LSP's goto_source.rs already passes PdbError on.

**What the first reader found on 1728.** All six cases in the issue are still answered. decode_document_name accepts any separator, returns an empty string for an empty blob and checks UTF-8 only after joining. decode_first_sequence_point has no range checks, checks the document row only at the first visible point, and returns None for a blob with no record. The existing model tests steer around these inputs and cite this issue. Root cause: crates/assembly/src/pdb/metadata.rs::decode_document_name validates the joined bytes instead of the separator and each part. crates/assembly/src/pdb/metadata.rs::decode_first_sequence_point discards the deltas it reads, never accumulates the IL offset, validates current_document only at the first visible point, and treats reaching the end of the blob as 'no visible point' even when no record followed the header or a document record. I read the reference's source and found three things the issue lacks or gets slightly wrong. (1) AddColumns refuses an end column >= ushort.MaxValue, so 0xFFFF is refused too, not only 0x10000; a start column of exactly 0xFFFF passes ReadColumn, but its end column is then refused unless the delta is negative. (2) AddOffsets refuses an accumulated IL offset that overflows int, which several hidden points with large deltas reach; we answer there. (3) ReadDocumentHandle also refuses a row id that is not a valid row id (above 0xFFFFFF); we check only the document in force at the point. A row past the table is our own decline and should stay. Keep a lone separator with no parts as the empty string: the reference answers that. The boundaries.tsv row for this file describes the grids, so update it if they change. The LSP consumer is crates/lsp/src/goto_source.rs, which already propagates PdbError. Real compilers do not write these blobs, so the FSharp.Core tests in pdb_fsharp_core.rs should not move.
- crates/assembly/src/pdb/metadata.rs:532 'if name_blob.is_empty() { return Ok(String::new()); }'
- crates/assembly/src/pdb/metadata.rs:535 'let separator = name_blob[0];' with no range check
- crates/assembly/src/pdb/metadata.rs decode_document_name: 'String::from_utf8(out).map_err(|_| PdbError::MalformedDocumentName)' runs on the joined bytes only
- crates/assembly/src/pdb/metadata.rs decode_first_sequence_point: 'current_document = c.read_compressed_u32().ok_or_else(err)?; continue;' with no check of row 0
- crates/assembly/src/pdb/metadata.rs mod tests, enum Want: 'NoneOrRefused' cites '(#1728)'
- dotnet-runtime/src/libraries/System.Reflection.Metadata/src/System/Reflection/Metadata/Internal/BlobHeap.cs:190 'if (separator > 0x7f)'

## 4. Parsing an assembly copies at most a fixed multiple of the file

Issue: [1340](https://github.com/WoofWare/borzoi/issues/1340). Size M. Value: performance.

**Claim.** `Ecma335Assembly::parse` copies or decodes at most a fixed multiple of the file's length (plus a small constant) out of the #Strings heap, the #Blob heap and the embedded resources, counted over all rows; past that it refuses the assembly with a named reader error. The channels covered are: names in every table, AssemblyRef keys and cultures, ManifestResource bytes, Constant values, and Method/Field/Property/MemberRef/TypeSpec signature blobs. Memory held by the later walk (`enumerate_type_defs`) is not claimed.

**First test.** Beside `parse_holds_a_shared_attribute_blob_once` in crates/assembly/tests/all/attribute_blob_memory.rs, using the same child process and `alloc_limit` bound. A new MetadataEmitter shape with 256 ManifestResource rows that all name one 256 KiB embedded resource. Today parse copies it 256 times (about 64 MiB from a file of about 260 KiB), so the child should end as `Limited::OutOfMemory` (read from the code, not run). Expected: the parse is refused with the new error inside the bound. Add one shape per string or blob column, listed from the schema in tables.rs.

**Files.** `crates/assembly/src/reader/metadata.rs`, `crates/assembly/src/reader/tables.rs`, `crates/assembly/src/reader/mod.rs`, `crates/assembly/src/reader/manifest.rs`, `crates/assembly/src/reader/typedefs.rs`, `crates/assembly/src/reader/members.rs`, `crates/assembly/src/reader/image.rs`, `crates/assembly/tests/all/attribute_blob_memory.rs`, `crates/assembly/tests/fixtures/assembly/MetadataEmitter/Program.cs`

**Suites.** borzoi-assembly

**Note.** One budget for the whole parse, not sharing per heap, which would change the model's String fields throughout. Charge only where bytes are copied or decoded: comparison-only reads must not be charged. A wrong refusal drops a whole real assembly, so take the multiple from a census: run bcl_ref_pack_sweep and projection_skip_sweep with the highest use printed, put the numbers in the commit, and leave wide headroom (16 times the file length plus 1 MiB is a guess, not a measurement). projection_skip_sweep is `#[ignore]`d and needs a populated NuGet package cache. If you can't run that census, skip the ticket. Keep the issue open for the walk's share.

**What the first reader found on 1340.** Only custom-attribute blobs are shared today. Every name, public key, resource and signature is still copied or decoded once per row that names it, so a small crafted DLL can make parse hold row count times entry size. No foundation touches the reader, and refusing past a budget is a correct answer. Root cause: crates/assembly/src/reader/tables.rs::Row::string and Row::blob (over crates/assembly/src/reader/metadata.rs::MetadataFile::string_at and blob_at) hand out borrowed heap slices, and each caller turns them into owned data with no accounting. Nothing in crates/assembly/src/reader/image.rs::parse bounds the total. This picks the issue's design (b), one budget, over (a), sharing per heap, because (a) changes the model's String fields throughout. Charge only where bytes are copied or decoded: comparison-only reads such as members.rs:1228 must not be charged. Charge a signature its blob length. The multiple must come from a census of real assemblies: run bcl_ref_pack_sweep and projection_skip_sweep with the budget printed, and leave wide headroom, because a wrong refusal drops a whole real assembly. My estimate, not measured: 16 times the file length plus 1 MiB is ample, since a row is itself several bytes and names are short. Keep the issue open, or file a follow-up, for the walk's share (decoded attribute values kept per member).
- crates/assembly/src/reader/members.rs:165 'still materialise an entry once per row that names it (#1340)' (doc of CustomAttributeIndex::build)
- crates/assembly/src/reader/manifest.rs:210 `let bytes = extract_embedded_resource(md, offset)?.to_vec();`
- crates/assembly/src/reader/manifest.rs:119 `let public_key = row.blob(5)?.to_vec();`
- crates/assembly/src/reader/typedefs.rs:105 `let name = md.string_at(row.int(1))?.to_string();`
- crates/assembly/src/reader/members.rs:1676 `let name = row.string(3)?.to_string(); // Name`
