#!/usr/bin/env python3
"""The recommended ask, over the matrix: `dotnet build -question -t:Build`, no target list."""
import os,sys,json,shutil,subprocess
import matrix as m, extra as x
from matrix import *
def ask2(r,n):
    f=f'{D}/tmp3.{n}.json'; g=f'{D}/tmp3.{n}.log'
    for y in(f,g):
        if os.path.exists(y): os.remove(y)
    b=q.snap(r)
    p=sh(['dotnet','build','-nologo','-nodeReuse:false','-m:1','-question','-t:Build','-getItem:ReferencePathWithRefAssemblies','-getResultOutputFile:'+f,f'-logger:ResultLogger3,{D}/logger3/out/logger3.dll;{g}','App/App.fsproj'],r)
    a=q.snap(r); w=[os.path.relpath(k,r) for k in a if a[k]!=b.get(k) and a[k]!='dir']
    ev=[json.loads(l) for l in open(g)] if os.path.exists(g) else []
    errs=[(os.path.basename(e['project'] or ''),e['error'][:60]) for e in ev if 'error' in e]
    ok=p.returncode==0 or (len(errs)>0 and all(e==('App.fsproj','Building target "CoreCompile" completely.') for e in errs[:1]) and all(e[0]=='App.fsproj' for e in errs))
    tf=[(os.path.basename(e['project'] or ''),'TASK '+e['taskfailed']) for e in ev if 'taskfailed' in e]
    if ok and any(x[0]!='App.fsproj' for x in tf) : ok=False; errs=errs+tf
    ours=None
    if ok and os.path.exists(f):
        ours={os.path.relpath(i['FullPath'],r):md(i['FullPath']) for i in json.load(open(f))['Items']['ReferencePathWithRefAssemblies'] if '/nix/store' not in i['FullPath'] and '.cache/borzoi' not in i['FullPath']}
    return ours,errs,w
def one(n):
    name,(setup,change)=n
    r=f'{D}/n3/{name}'; shutil.rmtree(r,ignore_errors=True); shutil.copytree(D+'/base',r,ignore=shutil.ignore_patterns('bin','obj'))
    setup and setup(r); b=build(r); c0,e0,_=ask2(r,name)
    change and change(r)
    o1,e1,w1=ask2(r,name); o2,e2,_=ask2(r,name)
    fixed=None
    if o2 is None:
        b1=build(r); o3,e3,_=ask2(r,name); fixed=(b1.returncode,'answers' if o3 is not None else ('none',e3[:1]))
        # truth is still checked below
        if o3 is not None: o2_=o3
    ours=o2 if o2 is not None else (o3 if fixed and fixed[1]=='answers' else None)
    rc,real,_=compiled(r)
    v='declines' if o2 is None else ('agree' if rc==0 and o2==real else 'WRONG' if rc==0 else 'entry fails')
    if o1!=o2: v+=' UNSTABLE'
    late=None if fixed is None or fixed[1]!='answers' else ('agree' if rc==0 and ours==real else 'WRONG' if rc==0 else 'entry fails')
    return dict(case=name,firstbuild=b.returncode,beforechange='answers' if c0 is not None else e0[:1],v=v,why=e2[:1],after_one_build=fixed,then=late,wrote=w1[:5],ours=ours if 'WRONG' in (v,late) else None,real=real if 'WRONG' in (v,late) else None)
if __name__=='__main__':
    C={**m.C,**x.C}
    names=sys.argv[1:] or list(C)
    with ThreadPoolExecutor(3) as ex:
        for z in ex.map(one,[(k,C[k]) for k in names]): print(json.dumps(z),flush=True)
