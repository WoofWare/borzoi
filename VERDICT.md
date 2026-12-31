**Verdict:** give renamed properties and literals no answer under either name. It is smaller than the change, and it closes except for one narrow case that needs a ruling.

**Comparison** (ran, against FCS). The grids cover 2,160 property types, 72 more hidden by a `.fsi`, and 72 literal modules. Each was run as a normal and a reference DLL.

| | Wrong: properties, normal / reference | Wrong: literals | Wrong: `.fsi`, reference |
|---|---|---|---|
| main | 3,699 / 3,811 | 168 in each | 44 |
| the change | 0 / 28 | 40 / 72 | 3 |
| recommended | 0 / 0 | 0 / 0 | 9 |

- **The change with its findings fixed:** the grids show wrong answers beyond the five rounds' list.
- **No answer for the whole type:** it needs the same detection plus the `members_withheld` checks, and the grids found no use for it.

**Claim:** a property or literal that `[<CompiledName>]` renames has no answer under its F# or compiled name, and nothing older or inherited is given instead. A property that shares its compiled name has none either.

**How the reader knows**
- **Accessors:** they keep the F# name. The reader refuses both names if `get_X`/`set_X` sits on a property not called `X`. It refuses `X` if a non-private `specialname` accessor belongs to no property.
- **Signature:** every compiled name that a property's `CompiledName` gives is refused on all types in that assembly. This covers accessors that a reference assembly omits. fsc forbids `--staticlink` with reference assemblies (read).
- **Literals:** main already refuses them; the F# name is now recorded too.

**What it can't see:** a reference assembly where a `.fsi` hides a property compiled to the name of a visible, *unrenamed* one. The visible one can get the hidden one's type or `Obsolete` mark: those are the 9. The name still goes to the right member, and main is wrong there too. I'd file it separately, but **the user should rule**, since reference assemblies are in domain. An undecodable signature leaves the same gap (inferred).

**Why nothing older is given:** both names go in `skipped_members`, which lookups already treat as "may be here". One addition: if the name is skipped, the whole path declines, including the type in front. That also fixes main's wrong qualifiers.

**Cost**
- Of 122 F# DLLs in the local cache (one per file name), only Suave's `setCookie` is refused, so no false alarms. ExtCore isn't in that cache.
- On the change's fixture, 23 uses agree in each DLL; the change has 44 and 15.
- Four documentation-ID hits in a fixture become misses.
- An unrenamed property loses its answer if its assembly uses that name as a compiled name.

**Delete:** `source_name` on `Property` and `Field`, `members_withheld` and its checks, the accessor type comparison, reference-assembly detection, the display, doc-ID and LSP edits, `type_writer.rs`, both new `fcs-dump` operations and the package sweep.

**Keep:** the `specialname` flag, `open type` hiding both spellings of a skipped name, and the fixture.

**Test:** a closed grid instead of hand-picked cases:
- kind of accessor, access, order, same or different type, static or instance, kind of owner, partner renamed or not;
- an older type and a base with the same names;
- both DLLs.

Each renamed name must decline. Everything else must decline or match FCS in target, type and `Obsolete`. An unrenamed `Q` in each type must answer where main does, so the test can't pass by declining everything. FCS's existing `uses` operation gives the targets. Types can come from what the generator wrote.

**What the findings share:** most come from publishing facts about a renamed member (type, nullability, attributes, ownership) that the metadata doesn't reliably hold, or from tests that grade those facts.

Could each still happen?
- **Round 1:** no; the nullability and `Obsolete` mix-ups survive only in the `.fsi` case.
- **Round 2:** the wrong type only in the `.fsi` case; the others no.
- **Round 3:** `Obsolete` only in the `.fsi` case; the manifest needs updating.
- **Round 4:** no; the `open type` and synthetic-lookup fixes are kept, and the oracle code goes.
- **Round 5:** no.

**Patches** apply to `d722e3827`:
- `./recommended-product.patch` (10 source files and one test, against the change's 22 source files)
- `./recommended-with-tests.patch` (adds the change's test, adapted, with my probes and debug prints)
- `gen.py` and `genlit.py` there generate the grids.

**Still to do:** update the `DocIdsFs.txt` manifest and `fsharp_member_diff::the_env_projects_every_member_fcs_bound`; both fail as expected. I ran only related tests, no full suites, sweeps or project corpus gate. The `--staticlink` run proves little: everything declined, on main too.

My worktree, build folder and refs are removed.
