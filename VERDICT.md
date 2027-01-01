**Verdict:** narrow it and rebuild; don't patch round 3. I only read code and ran nothing.

There is one cause. The view starts from metadata access, then opens or closes each kind of member by its own rule. Anything a rule forgets stays visible: round 3's findings 2–5. Starting hidden fixes those, but not wrong matches (round 2's finding 1, round 3's finding 1). Those come from matching type members by name and slot, so type members should leave the claim.

**Recommended claim:** "A friend sees the library's internal modules, types, exceptions, abbreviations, union cases and module values. Every internal type member is marked, never shown."

**Construction**
- Public declarations keep the public view.
- Hide everything beneath a type or module that only friends see: nested rows, members, accessors, fields, literals. Keep the rows: `is_static_class` (assembly_env.rs:4257) reads a missing constructor as a static class.
- Open a nested type or module only through `joined_path`.
- Open a module value or literal only if one signature entry matches one physical member (existing `slot_candidates`). Otherwise mark it.
- Take cases from the signature alone, as `apply_union_cases` does.
- For type members, mark source names from the signature (`tcaug.adhoc`, plus representation fields), and the property name for accessors. On public types, mark only internal names. On internal types, also mark every hidden row's name.
- Leave internal extension members hidden and unmarked. `extension_member_names` already lists them whatever their access.

A mark on a module is expensive: `fold_container_into` (assembly_env.rs:4708) then distrusts the module's whole `open`. Pin and count those.

**Goes:** `friend_type_members`, the `DocKey`/`TypeMemberTargets` additions, `representation_members`, and the raising of case makers, delegates and fields. Also about 1,150 changed lines that only re-indent existing tests.

**Stays:** `friend_sees`, a smaller `publicise`, `mark`, the refusal for an incomplete signature, and the two-build test. My estimate is 200–250 production lines (now about 1,000) and 350–400 test lines.

**Split**
1. This claim.
2. C# libraries (`raise_metadata_access`, no findings so far).
3. Choosing the view by project name.
4. Type members, only if measurements justify it, matched by full signature.

**Friends gain** internal names, and both kinds of wrong answer go: the issue's `C1`, and public overloads chosen over internal ones.

**Friends lose**
- Against today: answers for a public member that shares its name with an internal one, including correct ones.
- Against the full view: members, constructors, record fields and enum values of internal types, and internal members of public types.

The report can't size this. Its 4 of 442 libraries (11 types, 40 names) counts only ambiguous names, and marks will now be far more common. Before round 1, count the marked names that also have a public member.

**The test:** keep comparing the two builds, with three changes.
- Before setting marks aside, require that everything public in the friend view is public in the erased build. Today `set_aside_marked` removes marked names from both sides, which can hide a leak.
- Types, cases and module values must be equal, apart from pinned marks. Each type member must be equal or marked.
- Generate container access × declaration kind × {public, internal, private, left out of the `.fsi`} × `--realsig` on/off. Four of round 3's five findings needed `--realsig+`, which I found in no test.

Both builds go through our reader, so change 3 still needs a check against F# itself.

**Could each finding still happen?**

Round 2
1. Case maker by name: no, makers aren't raised.
2. Exception abbreviation: no, provided a missing row never refuses the library.
3. Property marked as `get_X`: no, if one function produces all names.
4. Renamed overloads: no, same condition.
5. No matching member: no for types, which are marked without looking for one. An unmatched module value must be marked under its source name too; today's skip records only the compiled name.

Round 3
1. Renamed indexer: no, accessors are never raised.
2. Omitted nested declarations: no, hidden from the start.
3. Getter beside setter: no, same.
4. Method named like a case field: no, there's no exemption by name.
5. Private literal: no, hidden from the start.

**Remaining risk:** a module value matched to a hidden helper. The one-to-one count covers a shared slot. F# also compares compiled names between signature and implementation (SignatureConformance.fs:506), but renamed properties got past that, so include renamed module values in the generator.

I removed the `refs/tmp-2502f` refs and changed nothing else.
