#!/usr/bin/env python3
"""The parked change's producer grid, reshaped so every real build succeeds:
browser platform versions are 1.0 (the only one the SDK accepts, NETSDK1140),
and a producer of several frameworks spelt `NET8.0` among them is left out:
its consumers' real builds fail (NETSDK1005: the referring build asks it for
`TargetFramework=net8.0`, and the assets lookup is case-sensitive).
The parked change's producer grid, rebuilt: write every producer of up to
three builds of the palette and the twelve F# consumers, restore each
consumer, drop the producers its restore finds incompatible, restore again,
then run compare.py on each consumer. usage: grid.py ROOT"""
import itertools, json, os, subprocess, sys

ROOT = sys.argv[1]
HERE = os.path.dirname(os.path.abspath(__file__))
B = lambda a, p="": (a, p)
NET8, NET10, NS20 = B("net8.0"), B("net10.0"), B("netstandard2.0")
BROWSER = B("net10.0-browser")
BROWSER_2 = B("net10.0-browser", "<TargetPlatformIdentifier>browser</TargetPlatformIdentifier><TargetPlatformVersion>1.0</TargetPlatformVersion>")
BROWSER_NET8 = B("net8.0-browser")
BANANA = B("banana", "<TargetFrameworkIdentifier>.NETCoreApp</TargetFrameworkIdentifier><TargetFrameworkVersion>v10.0</TargetFrameworkVersion>")
UPPER = B("NET8.0")
PALETTE = [NET8, NET10, NS20, BROWSER, BROWSER_2, BROWSER_NET8, BANANA, UPPER]
CONSUMERS = [NET10, NET8, BROWSER,
             B("net10.0-browser", "<TargetPlatformIdentifier>browser</TargetPlatformIdentifier><TargetPlatformVersion>1.0</TargetPlatformVersion>"),
             BROWSER_NET8,
             B("app", "<TargetFrameworkIdentifier>.NETCoreApp</TargetFrameworkIdentifier><TargetFrameworkVersion>v10.0</TargetFrameworkVersion><TargetPlatformIdentifier>browser</TargetPlatformIdentifier><TargetPlatformVersion>1.0</TargetPlatformVersion>")]


def plain(b):
    return not b[1] and "-" not in b[0] and b[0] == b[0].lower()


def project_file(builds, items):
    fw = (f"<TargetFramework>{builds[0][0]}</TargetFramework>" if len(builds) == 1
          else f"<TargetFrameworks>{';'.join(b[0] for b in builds)}</TargetFrameworks>")
    gated = "".join(f"<PropertyGroup Condition=\"'$(TargetFramework)' == '{a}'\">{p}</PropertyGroup>"
                    for a, p in builds if p)
    return f'<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup>{fw}</PropertyGroup>{gated}<ItemGroup>{items}</ItemGroup></Project>\n'


def write(p, t):
    os.makedirs(os.path.dirname(p), exist_ok=True)
    open(p, "w").write(t)


producers = []
for n in range(1, 4):
    for combo in itertools.combinations(PALETTE, n):
        if len({a.lower() for a, _ in combo}) == n and not (n > 1 and UPPER in combo):
            producers.append(list(combo))
names = [f"P{i:03}" for i in range(len(producers))]
for name, builds in zip(names, producers):
    write(f"{ROOT}/{name}/{name}.csproj", project_file(builds, ""))
    write(f"{ROOT}/{name}/C.cs", f"namespace {name} {{ public class C {{}} }}\n")
refs = lambda ns: "".join(f'<ProjectReference Include="../{n}/{n}.csproj" />' for n in ns)
for c, consumer in enumerate(CONSUMERS):
    for only_plain in (False, True):
        app = f"App{c}{'p' if only_plain else ''}"
        chosen = [n for n, b in zip(names, producers) if not only_plain or all(plain(x) for x in b)]
        write(f"{ROOT}/{app}/App.fs", f"module {app}\nlet x = 1\n")
        path = f"{ROOT}/{app}/{app}.fsproj"
        write(path, project_file([consumer], '<Compile Include="App.fs" />' + refs(chosen)))
        subprocess.run(["dotnet", "restore", "-nologo", "-v:q", path], capture_output=True)
        assets = json.load(open(f"{ROOT}/{app}/obj/project.assets.json"))
        refused = {k.split("/")[0] for t in assets["targets"].values() for k, v in t.items()
                   if v.get("type") == "project" and str(v.get("framework", "")).startswith("Unsupported")}
        write(path, project_file([consumer], '<Compile Include="App.fs" />' + refs([n for n in chosen if n not in refused])))
        out = subprocess.run(["python3", f"{HERE}/compare3.py", path, "--label", f"grid2/{app}",
                              "--targets", "BeforeBuild;BuildOnlySettings;PrepareForBuild;PreBuildEvent;ResolveReferences",
                              "--query-prop", "DisablePackageAssetsCache=true"],
                             capture_output=True, text=True).stdout
        print(out.strip(), flush=True)
