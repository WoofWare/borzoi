# #2113: item metadata in a child element that holds only whitespace

**It's already fixed on `main`** (`9dddaa8`). I changed nothing, so `claude/whitespace-metadata-2113` has no commit. The issue can be closed.

## What happens now

`<ReferenceOutputAssembly>&#32;</ReferenceOutputAssembly>` is read as one space, as MSBuild reads it.

- **The rule** is `run_is_whitespace_node` in `crates/msbuild/src/document.rs`. MSBuild drops a run of whitespace written literally or as `&#x20;`, and keeps one that has a decimal reference such as `&#32;`.
- **Every metadata reader goes through it** (`collect_element_text`), so this isn't special to `ReferenceOutputAssembly`.
- **When it was fixed:** the rule was on `main` by 19 December, and the issue was filed on the 25th from an older list. This checkout's history is cut off at 19 December, so I can't name the commit.

## Real builds beside our answer

Ten projects App → Lib → Deep, all F#, built with SDK 10.0.401 (`-restore -t:Build -getItem:ReferencePath`) and then read by the server's own reference code. "Declined" means that we mark the reference list as incomplete.

| `ReferenceOutputAssembly` on App → Lib | The build references | We reference | |
|---|---|---|---|
| child `&#32;` (the issue's example) | Deep | nothing | declined |
| child `&#9;` | Deep | nothing | declined |
| child `<![CDATA[ ]]>` | Deep | nothing | declined |
| child `&#32;` over an attribute `true` | Deep | nothing | declined |
| child `&#32;` in an `Update` | Deep | nothing | declined |
| child `&#32;` in an `ItemDefinitionGroup` | nothing | nothing | declined |
| attribute `" "` | Deep | nothing | declined |
| child `&#x20;` | Lib, Deep | Lib, Deep | exact |
| child of two literal spaces | Lib, Deep | Lib, Deep | exact |

With `IncludeAssets` as a child `&#32;`, the build references Lib and Deep. We reference Lib and decline.

An eleventh project, `OutputItemType` as `&#32;`, doesn't build: MSBuild rejects it (MSB4028). That's out of scope.

We never reference anything that the build doesn't. Nothing follows Deep alone, because the server has no way to say "what Lib references, but not Lib". That is the known limit from #1189.

## What already guards it

`computed_metadata_diff::published_metadata_are_msbuilds_or_declined` tries `&#32;`, `&#x20;`, `<![CDATA[ ]]>` and hostile whitespace as a child element, alone and over an attribute. It does so for every published metadatum of `<PackageReference>` and `<ProjectReference>`, against real MSBuild. `element_contents_diff` does the same for element text in general.

I dropped the decimal rule and reran the first of these: it fails, with 45 cells wrong. With the rule back it passes, as do `element_contents_diff` and `a_write_under_an_unsettled_gate_resolves_only_where_both_worlds_agree`.

## Not checked

- No subagent review and no full gate, because nothing changed.
- The real builds above came from a throwaway test, which isn't committed.
- They ran on SDK 10.0.401 only.
