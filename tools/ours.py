#!/usr/bin/env python3
"""Reimplementation of crates/lsp/src/csharp_compiler.rs ask/rewrite/compile.
usage: ours.py DOTNET PROJECT OUTDIR [-g K=V]... [-s KEY=PATH]..."""
import json, os, subprocess, sys, posixpath
TARGETS = "_CheckForBuildWithNoBuild;BeforeBuild;BuildOnlySettings;PrepareForBuild;PreBuildEvent;ResolveReferences;PrepareResources;ResolveKeySource;Compile"
QP = [("SkipCompilerExecution","true"),("ProvideCommandLineArgs","true"),("BuildProjectReferences","false"),("DisablePackageAssetsCache","true"),("NonExistentFile","__NonExistentSubDir__/__NonExistentFile__")]
def psw(k,v): return f"-p:{k}=" + v.replace('%','%25').replace(';','%3B')
def env():
    e = dict(os.environ); e["DOTNET_CLI_USE_MSBUILD_SERVER"]="0"; return e
def last_error(t):
    ls = t.splitlines(); er=[l for l in ls if "error" in l]
    return (er[-1] if er else (ls[-1] if ls else "")).strip()
def ask(dotnet, project, globals_):
    d = os.path.dirname(project)
    cmd = [dotnet,"msbuild","-nologo","-m:1","-nodeReuse:false",f"-t:{TARGETS}"] + [psw(k,v) for k,v in QP] + ["-getItem:CscCommandLineArgs","-getProperty:RoslynTargetsPath","-getProperty:CscToolPath","-getProperty:CscToolExe"] + [psw(k,v) for k,v in sorted(globals_.items())] + [project]
    r = subprocess.run(cmd, cwd=d, env=env(), capture_output=True, text=True)
    if r.returncode != 0: raise SystemExit(f"DECLINE MsbuildFailed: {last_error(r.stdout)}")
    try: j = json.loads(r.stdout)
    except Exception as e: raise SystemExit(f"DECLINE Unreadable {e}: {r.stdout[:500]}")
    prop = lambda n: (j.get("Properties",{}).get(n) or "")
    for t in ["CscToolPath","CscToolExe"]:
        if prop(t): raise SystemExit(f"DECLINE ProjectChoosesCompiler {t}")
    roslyn = prop("RoslynTargetsPath")
    if not roslyn: raise SystemExit("DECLINE RoslynTargetsPath empty")
    args = [i["Identity"] for i in j.get("Items",{}).get("CscCommandLineArgs",[]) if isinstance(i.get("Identity"),str)]
    if not args: raise SystemExit("DECLINE NoArguments")
    return os.path.join(d, roslyn, "bincore", "csc.dll"), d, args
KIND = dict(out="Out",refout="Drop",doc="Redirect",pdb="Redirect",errorlog="Redirect",generatedfilesout="Drop",target="N",t="N",platform="N",recurse="I",reference="R",r="R",addmodule="I",link="I",l="I",analyzer="I",a="I",additionalfile="I",analyzerconfig="I",embed="I",win32res="I",win32icon="I",win32manifest="I",nowin32manifest="N",resource="I",res="I",linkresource="I",linkres="I",debug="N",optimize="N",o="N",deterministic="N",refonly="N",instrument="N",sourcelink="I",warnaserror="N",warn="N",w="N",nowarn="N",ruleset="I",reportanalyzer="N",skipanalyzers="N",checked="N",unsafe="N",define="N",d="N",langversion="N",nullable="N",features="N",delaysign="N",publicsign="N",keyfile="I",keycontainer="I",highentropyva="N",nologo="N",noconfig="N",parallel="N",baseaddress="N",checksumalgorithm="N",codepage="N",utf8output="N",main="N",m="N",fullpaths="N",filealign="N",pathmap="N",errorendlocation="N",preferreduilang="N",nosdkpath="N",sdkpath="I",nostdlib="N",subsystemversion="N",lib="I",errorreport="N",appconfig="I",moduleassemblyname="N",modulename="N",reportivts="N")
def split_option(a):
    if a.startswith('/') or a.startswith('-'): rest=a[1:]
    else: return None
    if ':' in rest: name,value = rest.split(':',1)
    else: name,value = rest,None
    if '/' in name: return None
    return name.rstrip('+-').lower(), value
def rewrite(args, out_dir, subs):
    res=[]; output=None
    for a in args:
        if a.startswith('@'): raise SystemExit(f"DECLINE response file {a}")
        so = split_option(a)
        if so is None: res.append(a); continue
        name,value = so
        if name not in KIND: raise SystemExit(f"DECLINE unknown option {a}")
        k = KIND[name]
        c = a[1:].find(':'); spelt = a[:1+c] if c>=0 else a  # mirrors &argument[..1+find.unwrap_or(len-1)]
        if k in ("I","N"): res.append(a)
        elif k=="Drop": pass
        elif k=="Out":
            if not value: raise SystemExit("DECLINE out no file")
            if output: raise SystemExit("DECLINE two outs")
            f = value.strip('"')
            fn = posixpath.basename(f.rstrip('/')) if not f.endswith('..') else None  # approx Path::file_name
            if not fn or fn=='..': raise SystemExit("DECLINE out no name")
            ours = os.path.join(out_dir, fn); res.append(f"{spelt}:{ours}"); output=ours
        elif k=="Redirect":
            if not value: raise SystemExit("DECLINE redirect no file")
            if ',' in value: f,suf = value.split(',',1); suf=','+suf
            else: f,suf=value,''
            f=f.strip('"'); fn=posixpath.basename(f.rstrip('/'))
            if not fn or fn=='..': raise SystemExit("DECLINE redirect no name")
            res.append(f"{spelt}:{os.path.join(out_dir,fn)}{suf}")
        elif k=="R":
            v = value or ""
            if '=' in v: alias,p = v.split('=',1)
            else: alias,p=None,v
            if not p or ';' in p or ',' in p: raise SystemExit(f"DECLINE reference not one file {a}")
            if p in subs: res.append(f"{spelt}:{alias}={subs[p]}" if alias else f"{spelt}:{subs[p]}")
            else: res.append(a)
    if not output: raise SystemExit("DECLINE no out")
    return res, output
def main():
    dotnet, project, out_dir = sys.argv[1], os.path.abspath(sys.argv[2]), os.path.abspath(sys.argv[3])
    g={}; s={}; rest=sys.argv[4:]
    while rest:
        f,v = rest[0], rest[1]; rest=rest[2:]
        k,val = v.split('=',1)
        (g if f=='-g' else s)[k]=val
    if os.environ.get("COMPILE_FROM"):
        st=json.load(open(os.environ["COMPILE_FROM"])); csc, d, args = st["csc"], os.path.dirname(project), st["args"]
    else:
        csc, d, args = ask(dotnet, project, g)
    json.dump({"csc":csc,"args":args}, open(os.path.join(out_dir,"..", os.path.basename(out_dir)+".step.json"),"w"), indent=1)
    if os.environ.get("ASK_ONLY"): print("ASKED"); return
    new, output = rewrite(args, out_dir, s)
    json.dump(new, open(os.path.join(out_dir,"..", os.path.basename(out_dir)+".rewritten.json"),"w"), indent=1)
    r = subprocess.run([dotnet,"exec",csc]+new, cwd=d, env=env(), capture_output=True, text=True)
    if r.returncode!=0: raise SystemExit(f"DECLINE CompilerFailed: {last_error(r.stdout)}")
    print("OK", output)
main()
