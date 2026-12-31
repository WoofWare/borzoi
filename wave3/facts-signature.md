# What an F# library's signature says about its modules and unions

Groundwork for a new name resolution (it changes few answers by itself, and is worth having whatever comes next). An experiment showed that our reader of F# libraries (`crates/assembly`, the pickle reader) lacks six facts that F# has. You take three. Background, if you want it: `git fetch origin claude/cloud-report/name-environment`, its section "What the reader must learn from the signature".

1. **#2292**, branch `claude/signature-attributes-2292`, report `2292`. Read `[<AutoOpen>]` and `[<RequireQualifiedAccess>]` from the library's signature data, not from the IL. This is a wrong answer today: the experiment's folder `autoopen/` (branch `claude/name-environment-spike`) has a program.
2. **#2104**, branch `claude/private-cases-2104`, report `2104`. Read a union's private cases, and tell them apart from a signature that hides what the type is. A private case takes its name from an earlier value or case, so the earlier one must no longer be the answer. Only the reader's fact and that one use of it: don't start on the order of names in general, which is on hold (76 issues wait for the new design).

For each: grade the reader against F# itself (fcs-dump's view of the same DLL), over generated libraries and over the real ones in the NuGet cache, and pin what we can't read. Two other sessions change the same crate, for units of measure (#2201, #2207) and for active patterns and renamed members (#108, #2171, #2197): keep your changes to your own part of the reader.
