# #2279: a plan to read C# project references by asking MSBuild

- **Branch:** `claude/csharp-references-plan-2279`, one commit, `24acc7e`, on `origin/main` `fb13839`. It adds `docs/csharp-references-from-msbuild-plan.md` and nothing else.
- **Status:** a plan, no code. For an independent read before any code, as you asked.

## What the experiments settled

Each is in the plan with its numbers; SDK 10.0.401 and SDK 8.0.425, in the devshell.

1. **The query** is `dotnet msbuild -t:ResolveProjectReferences -p:BuildProjectReferences=false`, started by the install's own launcher in the entry's directory, with a logger reading each project start's global properties. It agrees with a real `dotnet build` on every (project, global properties) pair, once the run's own properties are stripped:
   - #2277's fixture, on SDK 10, and in its SDK 8 form;
   - the hunt's nine wrong rows;
   - W1 to W4;
   - all 48 cells of the cross table;
   - four F#-in-between rows;
   - the six producer-grid entries whose builds succeed.

   That is 71 entries in all. The two edges to one project show as two global sets, which the rule declines. The grid's other six entries can't be graded: their real builds fail, while the query succeeds.
2. **The C# projects behind the entry.** Querying each with its reported globals gives what its own build references inside the entry's build: 5 entries, every member agrees.
3. **Exact global properties** come through MSBuild's API: `ProjectStartedEventArgs.GlobalProperties`, in a logger built for `net8.0`. It loads under both SDKs; built for `net10.0`, SDK 8 can't load it.
4. **SDK and `global.json` (#1853).** In-process `MSBuildLocator.RegisterDefaults()` loaded MSBuild 10.0.401 under a `global.json` pinning 8.0.425. The out-of-process query ran 8.0.425. A `net10.0` process does load SDK 8's MSBuild through `RegisterMSBuildPath`, with the same answer.
5. **Disk.** The query writes only the entry's `obj/…/<name>.assets.cache`. With `-p:ProjectAssetsCacheFile=<elsewhere>`, nothing in the user's tree changes.
6. **Time.** On a 50-project graph, cold: the entry's query 2.6 s, and all 39 C# members in one batched run 2.0 s.
7. **The F# project's own targets.** The query runs 24 of the entry's, user hooks included. That goes under the same option, with its text saying so.

## Still open, and said so in the plan

- Node reuse and the MSBuild server leaving nothing behind. My one try ran beside another build's nodes, and its counts told nothing apart.
- Time on a real repository.
- A child that reads the query's own `BuildProjectReferences` or `ProjectAssetsCacheFile`.

## The probe, so it can be rerun

- `probe/`: `Program.cs` reads a binary log's project starts (`replay`), or runs the query in process (`query`; `BORZOI_MSBUILD_PATH` picks an SDK).
- `compare.py`: the query against a real build, for one entry.
- `grid.py`: the producer grid, rebuilt.
- `members.py`: each member's query against its build inside the entry's.
- `logger/`: `StartLogger`, for `-logger:`.

The probe builds offline in the devshell: `dotnet build -o out`.
