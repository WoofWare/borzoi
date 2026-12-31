# Units of measure, and types that our reader drops without a word

Groundwork for a new name resolution, and each item is a wrong answer today. An experiment showed that our reader of F# libraries (`crates/assembly`, the pickle reader) drops some types and says nothing, so their names go to something else. Background: `git fetch origin claude/cloud-report/name-environment`, "What the reader must learn from the signature", point 4.

1. **#2201**, branch `claude/derived-units-2201`, report `2201`. A unit defined through another (`[<Measure>] type T = tesla`) isn't read.
2. **#1945**, branch `claude/inline-il-types-1945`, report `1945`. `voidptr`, `nativeptr`, `byref`, `ilsigptr`, and by the same cause perhaps `float<'u>` and others in FSharp.Core. Start with a list of every type that F# sees in FSharp.Core and we don't, and the same for 20 or so real F# packages: no name may go missing silently. Either we read it, or the name is marked as something we can't read, so that no older name is answered. The experiment says 46 types of Fantomas.FCS are dropped.
3. **#2207**, branch `claude/measure-parameters-2207`, report `2207`. A type's units of measure count among its parameters in F#, and the metadata has nothing for them.

Grade the reader against F# itself (fcs-dump's view of the same DLL). Two other sessions change the same crate, for attributes and private cases (#2292, #2104) and for active patterns and renamed members (#108, #2171, #2197): keep to your own part of the reader.
