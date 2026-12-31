# `InternalsVisibleTo`: a wrong answer from the server, in a valid program

This answers the question about the third follow-up of #2104. It's a report only: I haven't changed any code for it.

You were right to ask. I had only run it through sema's test harness. Now I've run a real project of two, through the
server's own path from the project file to the names, on `main` at `8b51c7316` (with only my #2467 on top).

```fsharp
// Lib/Lib.fs
namespace A
type Early = | C1
namespace B
type internal Whole = | C1
[<assembly: System.Runtime.CompilerServices.InternalsVisibleTo("App")>]
do ()
// App/App.fs, in App.fsproj, which references Lib.fsproj
module App
open A
open B
let private a = C1
```

- **It builds without an error, and `C1` is `B.Whole`.** The compiled program prints that for `(box a).GetType().FullName`.
- **The server says `A.Early.C1`** (`explain_token_at_position`, and the comparison below).
- **`mark_friend_surfaces_unread` isn't on `main`.** It's only on the branch `stage-i-friend-assemblies` (`603f6d148`).

**The real-project comparison can't see this bug.** `resolve_real_project_diff` reports 0 differences here, as F# says
`A.Early.C1` there too. `fcs-dump` checks the project without giving it an output name, and F# then names the assembly
after its last source file. That was `Two` in my project, which isn't a friend. When I added
`InternalsVisibleTo("Two")` to `Lib`, it failed as it should:

```
"App.fs":41..43 "C1" -> FCS Lib!B.Whole.C1, we gave Lib!A.Early.C1
```

So a fix needs `fcs-dump` to be told the project's assembly name as well. The whole-project gate very likely has the same
blind spot, but I haven't checked that.
