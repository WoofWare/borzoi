# Active patterns and renamed members of F# libraries

Groundwork for a new name resolution, and each item is a wrong or missing answer today. The reader is `crates/assembly` (the pickle reader).

1. **#108**, branch `claude/library-active-patterns-108`, report `108`. How many parameters a library's active pattern takes. The issue is old: check which of its parts already landed. How many it takes goes by its type, not by the parameters that its definition writes (#2156 is the same question for a project's own patterns; do that only if it comes for free).
2. **#2171**, branch `claude/shared-compiled-names-2171`, report `2171`. Functions that share a `[<CompiledName>]` lose their F# names.
3. **#2197**, branch `claude/renamed-members-2197`, report `2197`. A property or literal renamed by `[<CompiledName>]`.

If a name can't be read, it has to be marked as one we can't read, so that no older name is answered in its place. Grade the reader against F# itself (fcs-dump's view of the same DLL), over generated libraries and the real F# packages in the NuGet cache. Two other sessions change the same crate, for attributes and private cases (#2292, #2104) and for units of measure (#2201, #1945, #2207): keep to your own part of the reader.
