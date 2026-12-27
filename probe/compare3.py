#!/usr/bin/env python3
"""The reference query against a real `dotnet build` of one entry, failing
closed.

usage: compare2.py ENTRY [--tfm TFM] [--root DOTNET_ROOT] [--label L]

Both runs are read through the same logger (`StartLogger`, `-logger:`), which
writes every project start: its file, the targets asked of it, its global
properties and its parent. The build is `dotnet build` as a user runs it,
restore first. A pair is (project, global properties) for each start of a
project the entry's own build (outer or inner) asked to build, or to give its
target path; starts for `GetTargetFrameworks*`, `GetNativeManifest` and
`GetCopyToOutputDirectoryItems` are kept apart ("other").

The result's `verdict` is one of:
- `agree`: both sides ran, neither is empty where the entry has a project
  reference, and their pairs are equal;
- `differ`: both ran, and their pairs differ (both listed);
- `no reference`: both ran, both sides are empty, and MSBuild's own
  evaluation of each build the entry serves lists no `ProjectReference`
  (whatever file it is written in): there is nothing to answer;
- `error`: a step failed, the logger wrote nothing, or a side is empty where
  that evaluation lists a project reference. Never `agree`.

Pairs are sets: a reference listed twice is one pair on each side.
"""
import argparse, json, os, re, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
LOGGER = os.path.join(HERE, "..", "logger", "out", "logger.dll")
# Exactly what each run adds itself, by value.
OWN = {("BuildProjectReferences", "false"), ("NuGetInteractive", "false"),
       ("DisablePackageAssetsCache", "true")}
OTHER = ("GetTargetFrameworks", "GetNativeManifest", "GetCopyToOutputDirectoryItems")


def run(cmd, cwd, env):
    t = time.time()
    p = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True)
    return p.returncode, round(time.time() - t, 2), (p.stdout + p.stderr)[-2000:]


def starts(path):
    if not os.path.exists(path):
        return None
    with open(path) as f:
        # Only project starts: the logger also records each compiler's
        # command line (`task`), which has no parent.
        return [e for e in (json.loads(l) for l in f if l.strip()) if "task" not in e]


def pairs(events, entry):
    real = os.path.realpath(entry)
    entry_ids = {e["id"] for e in events if os.path.realpath(e["project"]) == real}
    counted, other = set(), set()
    for e in events:
        if e["parent"] not in entry_ids or os.path.realpath(e["project"]) == real:
            continue
        # The restore `dotnet build` runs first starts projects too.
        if "MSBuildIsRestoring" in e["globals"]:
            continue
        g = tuple(sorted((k, v) for k, v in e["globals"].items()
                         if (k, v) not in OWN and k not in ("MSBuildRestoreSessionId", "ExcludeRestorePackageImports")))
        key = (os.path.realpath(e["project"]), g)
        (other if any(t in (e["targets"] or "") for t in OTHER) else counted).add(key)
    return counted, other


def evaluated_references(entry, d, env, tfm):
    """Whether MSBuild's evaluation of any build the entry serves lists a
    `ProjectReference`: the one given, else each of its frameworks. None if
    an evaluation fails."""
    def items(props):
        # Not `run`, which keeps only the output's tail.
        p = subprocess.run(["dotnet", "msbuild", "-nologo", "-getItem:ProjectReference",
                            "-getProperty:TargetFrameworks", entry] + props,
                           cwd=d, env=env, capture_output=True, text=True)
        if p.returncode != 0:
            return None
        return json.loads(p.stdout)
    if tfm:
        got = items([f"-p:TargetFramework={tfm}"])
        return None if got is None else bool(got["Items"].get("ProjectReference"))
    outer = items([])
    if outer is None:
        return None
    frameworks = [f for f in outer["Properties"]["TargetFrameworks"].split(";") if f.strip()]
    if not frameworks:
        return bool(outer["Items"].get("ProjectReference"))
    any_refs = False
    for f in frameworks:
        got = items([f"-p:TargetFramework={f.strip()}"])
        if got is None:
            return None
        any_refs = any_refs or bool(got["Items"].get("ProjectReference"))
    return any_refs


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("entry")
    ap.add_argument("--tfm")
    ap.add_argument("--root")
    ap.add_argument("--label", default="")
    ap.add_argument("--targets", default="ResolveProjectReferences")
    ap.add_argument("--query-prop", action="append", default=[])
    a = ap.parse_args()
    env = dict(os.environ)
    if a.root:
        env["DOTNET_ROOT"] = a.root
        env["PATH"] = a.root + ":" + env["PATH"]
    env["DOTNET_CLI_USE_MSBUILD_SERVER"] = "0"
    entry = os.path.abspath(a.entry)
    d = os.path.dirname(entry)
    tfm = [f"-p:TargetFramework={a.tfm}"] if a.tfm else []
    has_refs = evaluated_references(entry, d, env, a.tfm)
    q_log, b_log = os.path.join(d, "query.starts"), os.path.join(d, "build.starts")
    for f in (q_log, b_log):
        if os.path.exists(f):
            os.remove(f)
    result = {"label": a.label}
    rc, t, out = run(["dotnet", "restore", "-nologo", "-v:q", entry], d, env)
    result["restore"] = rc
    rc_q, t_q, out_q = run(["dotnet", "msbuild", "-nologo", "-v:q", "-m:1", "-nodeReuse:false",
                            f"-t:{a.targets}", "-p:BuildProjectReferences=false"] + [f"-p:{x}" for x in a.query_prop] + [
                            f"-logger:StartLogger,{LOGGER};{q_log}", entry] + tfm, d, env)
    rc_b, t_b, out_b = run(["dotnet", "build", "-nologo", "-v:q", "-m:1", "-nodeReuse:false",
                            f"-logger:StartLogger,{LOGGER};{b_log}", entry] + tfm, d, env)
    result.update({"query_rc": rc_q, "query_s": t_q, "build_rc": rc_b, "build_s": t_b})
    q, b = starts(q_log), starts(b_log)
    errors = []
    if rc != 0: errors.append("restore failed")
    if has_refs is None: errors.append("MSBuild's evaluation of the entry failed")
    if rc_q != 0: errors.append("query failed: " + out_q.strip().splitlines()[-1] if out_q.strip() else "query failed")
    if rc_b != 0: errors.append("build failed: " + out_b.strip().splitlines()[-1] if out_b.strip() else "build failed")
    if q is None: errors.append("the query's logger wrote nothing")
    if b is None: errors.append("the build's logger wrote nothing")
    if q is not None and b is not None:
        (qc, qo), (bc, bo) = pairs(q, entry), pairs(b, entry)
        if has_refs and not qc: errors.append("the query's side is empty")
        if has_refs and not bc: errors.append("the build's side is empty")
        result["query"] = [[p, dict(g)] for p, g in sorted(qc)]
        result["build"] = [[p, dict(g)] for p, g in sorted(bc)]
        result["query_other"] = len(qo)
        result["build_other"] = len(bo)
        if not errors:
            if not has_refs and not qc and not bc:
                result["verdict"] = "no reference"
            elif not has_refs:
                errors.append("a side starts a project where the evaluation lists no reference")
            else:
                result["verdict"] = "agree" if qc == bc else "differ"
    if errors:
        result["verdict"] = "error"
        result["errors"] = errors
    print(json.dumps(result))


main()
