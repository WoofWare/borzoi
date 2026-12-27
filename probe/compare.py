#!/usr/bin/env python3
"""Run the reference query and a real build of one entry project, and compare
which builds of its referenced projects each starts.

usage: compare.py ENTRY [--tfm TFM] [--root DOTNET_ROOT] [--query-only] [--label L]

Prints one JSON object: the query's and the build's (project, globals) for each
project the entry's build itself started (direct children of the entry's
outer or inner build), with the properties each run adds itself stripped, and
whether they agree, plus timings."""
import json, os, subprocess, sys, time, argparse

PROBE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "out", "probe.dll")
# Properties a run sets itself, which are not the user's build's.
OWN = {"MSBuildRestoreSessionId", "ExcludeRestorePackageImports", "NuGetInteractive",
       "BuildProjectReferences", "DesignTimeBuild"}


def run(cmd, cwd, env):
    t = time.time()
    p = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True)
    return p.returncode, time.time() - t, p.stdout + p.stderr


def starts(binlog, env):
    out = subprocess.run(["dotnet", PROBE, binlog], env=env, capture_output=True, text=True).stdout
    return [json.loads(l) for l in out.splitlines() if l.startswith("{")]


def children(events, entry):
    """(project, globals) of each project started by the entry's own builds,
    other than the entry itself, keeping only reference-reading targets."""
    entry_ids = {e["id"] for e in events if os.path.realpath(e["project"]) == os.path.realpath(entry)}
    found = set()
    for e in events:
        if e["parent"] in entry_ids and os.path.realpath(e["project"]) != os.path.realpath(entry):
            targets = e["targets"] or "Build"
            if any(t in targets for t in ("GetTargetFrameworks", "GetNativeManifest", "GetCopyToOutputDirectoryItems")):
                continue
            g = tuple(sorted((k, v) for k, v in e["globals"].items() if k not in OWN))
            found.add((e["project"], g))
    return found


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("entry")
    ap.add_argument("--tfm")
    ap.add_argument("--root")
    ap.add_argument("--label", default="")
    ap.add_argument("--query-only", action="store_true")
    a = ap.parse_args()
    env = dict(os.environ)
    if a.root:
        env["DOTNET_ROOT"] = a.root
        env["PATH"] = a.root + ":" + env["PATH"]
    d = os.path.dirname(os.path.abspath(a.entry))
    tfm = [f"-p:TargetFramework={a.tfm}"] if a.tfm else []
    rc, t_restore, log = run(["dotnet", "restore", "-nologo", "-v:q", a.entry], d, env)
    q = os.path.join(d, "query.binlog")
    rc_q, t_q, log_q = run(["dotnet", "msbuild", "-nologo", "-v:q", "-t:ResolveProjectReferences",
                            "-p:BuildProjectReferences=false", f"-bl:{q}", a.entry] + tfm, d, env)
    result = {"label": a.label, "restore": rc, "query_rc": rc_q, "query_s": round(t_q, 2)}
    query = children(starts(q, env), a.entry)
    result["query"] = [[p, dict(g)] for p, g in sorted(query)]
    if not a.query_only:
        b = os.path.join(d, "build.binlog")
        rc_b, t_b, log_b = run(["dotnet", "build", "-nologo", "-v:q", "--no-restore", f"-bl:{b}", a.entry] + tfm, d, env)
        build = children(starts(b, env), a.entry)
        result.update({"build_rc": rc_b, "build_s": round(t_b, 2),
                       "build": [[p, dict(g)] for p, g in sorted(build)],
                       "agree": query == build})
    print(json.dumps(result))


main()
