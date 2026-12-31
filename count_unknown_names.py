#!/usr/bin/env python3
"""Count the #if names that borzoi can't decide, per project and framework.

usage: count_unknown_names.py PROJECT.fsproj [PROJECT.fsproj ...] > counts.jsonl

Run it inside the borzoi devshell (`nix develop --command python3 ...`) on
projects that are restored. It only evaluates (`dotnet msbuild -getItem`); it
runs no targets and writes nothing.

For each project, and each of its target frameworks, it asks MSBuild for the
Compile items, `DefineConstants` and `OtherFlags`. Then it reads every
`#if`/`#elif` line of those files (including lines inside regions that a
build would skip, so the count is an upper bound) and sorts the names they
read:
- `defined`: in the evaluated `DefineConstants`, or `COMPILED`;
- `unknown`: not defined, and a name that borzoi says the build may add
  (`msbuild::BuildAddedSymbols::may_add` for a project with no platform:
  `TRACE`, `NULLABLE`, `CSWINRT3_0`, `*_OR_GREATER`, and framework names);
- `undefined`: anything else.
`worlds` is 2 to the power of the number of unknown names: how many symbol
sets the "answer under every set" idea would read the project under.

It also says whether `OtherFlags` might define a symbol, which makes borzoi
treat every name as one the build may add (`AnyNameAdded::Flags`).
"""
import json
import os
import re
import subprocess
import sys

IF_LINE = re.compile(r"^[ \t]*#(?:if|elif)\b(.*)$")
NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")


def may_add(name: str) -> bool:
    if name in ("TRACE", "NULLABLE", "CSWINRT3_0") or name.endswith("_OR_GREATER"):
        return True
    if name.startswith("NET"):
        rest = name[3:]
        return (rest == "" or rest[:1].isdigit()
                or any(rest.startswith(f) for f in ("COREAPP", "STANDARD", "FRAMEWORK")))
    return False


def flags_may_define(flags: str) -> bool:
    for flag in flags.replace('"', "").lower().split():
        switch = flag.lstrip("-/")
        if flag.startswith("@") or (len(switch) < len(flag) and (
                switch.startswith("define") or switch == "d" or switch.startswith("d:"))):
            return True
    return False


def evaluate(project: str, props: list[str]) -> dict:
    cmd = ["dotnet", "msbuild", "-nologo", os.path.abspath(project), "-getItem:Compile",
           "-getProperty:DefineConstants", "-getProperty:OtherFlags",
           "-getProperty:TargetFrameworks", "-getProperty:TargetFramework"] + props
    env = dict(os.environ, DOTNET_CLI_USE_MSBUILD_SERVER="0")
    out = subprocess.run(cmd, capture_output=True, text=True, env=env,
                         cwd=os.path.dirname(os.path.abspath(project)), timeout=300)
    if out.returncode != 0:
        raise RuntimeError(out.stdout[-400:] + out.stderr[-400:])
    return json.loads(out.stdout)


def writes_trace(project: str) -> bool:
    """Whether the project, or a Directory.Build.* above it, defines TRACE itself."""
    directory = os.path.dirname(os.path.abspath(project))
    candidates = [os.path.abspath(project)]
    while True:
        candidates += [os.path.join(directory, n)
                       for n in ("Directory.Build.props", "Directory.Build.targets")]
        parent = os.path.dirname(directory)
        if parent == directory:
            break
        directory = parent
    for path in candidates:
        try:
            text = open(path, encoding="utf-8-sig", errors="replace").read()
        except OSError:
            continue
        if re.search(r"<DefineConstants[^>]*>[^<]*\bTRACE\b", text):
            return True
    return False


def names_read(path: str) -> set[str]:
    try:
        text = open(path, encoding="utf-8-sig", errors="replace").read()
    except OSError:
        return set()
    names = set()
    for line in text.splitlines():
        m = IF_LINE.match(line)
        if m:
            expr = m.group(1).split("//")[0]
            names.update(NAME.findall(expr))
    return names


def one(project: str, framework: str | None) -> dict:
    props = [f"-p:TargetFramework={framework}"] if framework else []
    j = evaluate(project, props)
    p = j["Properties"]
    defined = {d.strip() for d in re.split(r"[;,]", p.get("DefineConstants", "")) if d.strip()}
    defined.add("COMPILED")
    # MSBuild's evaluated list holds the TRACE that the SDK adds in a <Choose>,
    # which borzoi leaves undecided (`ParsedProject::define_constants_uncertain`'s
    # docs). It's known only where the project itself writes it.
    if "TRACE" in defined and not writes_trace(project):
        defined.discard("TRACE")
    directory = os.path.dirname(os.path.abspath(project))
    files = [i.get("FullPath") or os.path.join(directory, i["Identity"])
             for i in j.get("Items", {}).get("Compile", [])]
    read: dict[str, int] = {}
    files_with_if = 0
    for f in files:
        ns = names_read(f)
        if ns:
            files_with_if += 1
        for n in ns:
            read[n] = read.get(n, 0) + 1
    unknown = sorted(n for n in read if n not in defined and may_add(n))
    return {
        "project": project,
        "framework": framework or p.get("TargetFramework") or "",
        "files": len(files),
        "files_with_if": files_with_if,
        "names_read": sorted(read),
        "defined": sorted(n for n in read if n in defined),
        "unknown": unknown,
        "undefined": sorted(n for n in read if n not in defined and not may_add(n)),
        "worlds": 2 ** len(unknown),
        "other_flags_may_define": flags_may_define(p.get("OtherFlags", "")),
        "files_reading_unknown": {n: read[n] for n in unknown},
    }


def main() -> None:
    for project in sys.argv[1:]:
        try:
            outer = evaluate(project, [])["Properties"]
            frameworks = [f.strip() for f in outer.get("TargetFrameworks", "").split(";") if f.strip()]
            for f in frameworks or [None]:
                print(json.dumps(one(project, f)), flush=True)
        except Exception as e:  # noqa: BLE001 - one bad project shouldn't stop the count
            print(json.dumps({"project": project, "error": str(e)[:500]}), flush=True)


if __name__ == "__main__":
    main()
