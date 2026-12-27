#!/usr/bin/env python3
"""For each project given, after a restore: the targets its evaluation
defines, by where the defining file lives — the SDK (under the .NET root), a
package (under the NuGet packages folder), restore's generated files (`obj/`),
or the project's own files (anything else). Uses `dotnet msbuild -pp`, whose
output marks where each imported file starts and ends.

usage: targets_census.py PROJECT..."""
import json, os, re, subprocess, sys

root = os.path.realpath(os.environ["DOTNET_ROOT"])
packages = os.path.realpath(os.environ.get("NUGET_PACKAGES", os.path.expanduser("~/.nuget/packages")))


def kind(path):
    p = os.path.realpath(path)
    if "/nix/store/" in p and "dotnet" in p:
        return "sdk"
    if p.startswith(root):
        return "sdk"
    raw = os.environ.get("NUGET_PACKAGES", "")
    if (p.startswith(packages) or (raw and path.startswith(raw)) or "/.nuget/packages/" in p
            or "-nuget-deps" in p or "-nuget-deps" in path):
        return "package"
    if "/obj/" in p:
        return "restore-generated"
    return "own"


for project in map(os.path.abspath, sys.argv[1:]):
    d = os.path.dirname(os.path.abspath(project))
    r = subprocess.run(["dotnet", "restore", "-nologo", "-v:q", project], cwd=d, capture_output=True)
    pp = os.path.join(d, "pp.xml")
    subprocess.run(["dotnet", "msbuild", "-nologo", "-v:q", f"-pp:{pp}", project], cwd=d, capture_output=True)
    text = open(pp).read() if os.path.exists(pp) else ""
    # The preprocessed file brackets each import with a comment naming the
    # file, and resumes the importing file after it with another.
    stack = [os.path.abspath(project)]
    counts, names = {}, {}
    for m in re.finditer(r"<!--\s*={5,}\s*(.*?)\s*={5,}\s*-->|<Target\s+Name=\"([^\"]+)\"", text, re.S):
        if m.group(1) is not None:
            body = m.group(1)
            lines = [l.strip() for l in body.splitlines() if l.strip()]
            if lines and lines[0].startswith("<Import"):
                stack.append(lines[-1])
            elif lines and lines[0].startswith("</Import>"):
                if len(stack) > 1:
                    stack.pop()
        else:
            k = kind(stack[-1])
            counts[k] = counts.get(k, 0) + 1
            if k != "sdk":
                names.setdefault(k, []).append(f"{m.group(2)} ({os.path.basename(stack[-1])})")
    os.remove(pp) if os.path.exists(pp) else None
    print(json.dumps({"project": project, "restore": r.returncode, "targets": counts,
                      "non_sdk": {k: v[:12] for k, v in names.items()}}))
