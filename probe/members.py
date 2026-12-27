#!/usr/bin/env python3
"""For each project App's real build started (a build of a C# member, with its
global properties), query that member with those global properties and
compare the builds it starts with the ones that member's build started
inside App's build. usage: members.py ENTRY_DIR (holding build.binlog)"""
import json, os, subprocess, sys
HERE = os.path.dirname(os.path.abspath(__file__))
LOGGER = os.path.join(HERE, "..", "logger", "out", "logger.dll")
OWN = {"MSBuildRestoreSessionId", "ExcludeRestorePackageImports", "NuGetInteractive", "BuildProjectReferences"}
SKIP = ("GetTargetFrameworks", "GetNativeManifest", "GetCopyToOutputDirectoryItems")
d = sys.argv[1]
events = [json.loads(l) for l in subprocess.run(["dotnet", os.path.join(HERE, "out", "probe.dll"), "replay",
          os.path.join(d, "build.binlog")], capture_output=True, text=True).stdout.splitlines() if l.startswith("{")]
by_id = {}
for e in events:
    by_id.setdefault(e["id"], e)
def kids(ev, parent_ids):
    out = set()
    for e in ev:
        if e["parent"] in parent_ids and e["id"] not in parent_ids:
            if any(s in (e["targets"] or "") for s in SKIP):
                continue
            out.add((e["project"], tuple(sorted((k, v) for k, v in e["globals"].items() if k not in OWN))))
    return out
members = {}
for e in events:
    if e["project"].endswith(".csproj") and not any(s in (e["targets"] or "") for s in SKIP):
        g = tuple(sorted((k, v) for k, v in e["globals"].items() if k not in OWN))
        members.setdefault((e["project"], g), set()).add(e["id"])
results = []
for (proj, g), ids in sorted(members.items()):
    theirs = kids(events, ids)
    out = os.path.join(d, "member.jsonl")
    if os.path.exists(out): os.remove(out)
    props = [f"-p:{k}={v}" for k, v in g]
    rc = subprocess.run(["dotnet", "msbuild", "-nologo", "-v:q", "-t:ResolveProjectReferences",
                         "-p:BuildProjectReferences=false", f"-logger:StartLogger,{LOGGER};{out}", proj] + props,
                        cwd=os.path.dirname(proj), capture_output=True).returncode
    q = [json.loads(l) for l in open(out)] if os.path.exists(out) else []
    root_ids = {e["id"] for e in q if e["parent"] in (-1, None)}
    ours = kids(q, root_ids)
    results.append({"member": proj, "globals": dict(g), "rc": rc, "agree": ours == theirs,
                     "query": sorted([p, dict(x)] for p, x in ours) if ours != theirs else len(ours),
                     "build": sorted([p, dict(x)] for p, x in theirs) if ours != theirs else len(theirs)})
for r in results:
    print(json.dumps(r))
