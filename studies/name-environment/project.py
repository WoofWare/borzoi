"""Programs as data: their text, the model's evaluation of them, and the comparison with F#."""
import random, json, subprocess, os, sys
from model import *

class T:   # a type specification
    def __init__(s,kind,name,arity=0,auto=False,rqa=False,cases=(),statics=(),fields=(),target=None):
        s.kind,s.name,s.arity,s.auto,s.rqa,s.cases,s.statics,s.fields,s.target=kind,name,arity,auto,rqa,list(cases),list(statics),list(fields),target
        s.id=None; s.sid={}
class D:   # any other declaration
    def __init__(s,k,**kw): s.k=k; s.__dict__.update(kw); s.id=None

class Writer:
    def __init__(s,fname): s.f=fname; s.lines=[]
    def put(s,ind,t): s.lines.append(' '*ind+t); return (s.f,len(s.lines))
    def text(s): return '\n'.join(s.lines)+'\n'

TV=['','<\'a>','<\'a, \'b>']
def write_type(w,ind,t,kw):
    at=[a for a,b in (('AutoOpen',t.auto),('RequireQualifiedAccess',t.rqa),('Struct',t.kind=='srecord')) if b]
    if at and kw=='type': w.put(ind,'[<'+'; '.join(at)+'>]')
    elif at: kw='and [<'+'; '.join(at)+'>]'
    h=f'{kw} {t.name}{TV[t.arity]}'
    if t.kind=='class':
        if t.statics:
            t.id=w.put(ind,h+' () =')
            for s in t.statics: t.sid[s]=w.put(ind+4,f'static member {s} = 1')
        else: t.id=w.put(ind,h+' () = class end')
    elif t.kind=='noctor': t.id=w.put(ind,h+' = class end')
    elif t.kind=='iface': t.id=w.put(ind,h+' = interface end')
    elif t.kind=='union': t.id=w.put(ind,h+' = | '+' | '.join(t.cases))
    elif t.kind=='enum': t.id=w.put(ind,h+' = '+' | '.join(f'{c} = {i}' for i,c in enumerate(t.cases)) if len(t.cases)>1 else h+f' = | {t.cases[0]} = 0')
    elif t.kind in('record','srecord'): t.id=w.put(ind,h+' = { '+'; '.join(f'{f} : int' for f in t.fields)+' }')
    elif t.kind=='abbrev': t.id=w.put(ind,h+' = '+t.target)

def write(w,ind,ds):
    for d in ds:
        k=d.k
        if k=='types':
            for i,t in enumerate(d.ts): write_type(w,ind,t,'type' if i==0 else 'and')
        elif k=='exn': d.id=w.put(ind,f'exception {d.name}')
        elif k=='val':
            if d.lit: w.put(ind,'[<Literal>]')
            d.id=w.put(ind,f'let {d.name} = '+('{| '+'; '.join(f'{f} = 1' for f in d.fields)+' |}' if d.fields else '1'))
        elif k=='ap': d.id=w.put(ind,f"let (|{'|'.join(d.names)}|) (q : int) = if q = 0 then {d.names[0]} else {d.names[-1]}")
        elif k=='module':
            at=[a for a,b in (('AutoOpen',d.auto),('RequireQualifiedAccess',d.rqa)) if b]
            if at: w.put(ind,'[<'+'; '.join(at)+'>]')
            d.id=w.put(ind,f"module {'rec ' if d.rec else ''}{d.name} =")
            if not d.ds: w.put(ind+4,'begin end')
            write(w,ind+4,d.ds)
        elif k=='open': d.id=w.put(ind,'open '+'.'.join(d.path))
        elif k=='opentype': d.id=w.put(ind,'open type '+'.'.join(d.path)+(['','<int>','<int, int>'][d.arity]))
        elif k=='alias': d.id=w.put(ind,f"module {d.name} = {'.'.join(d.path)}")
        elif k=='probe':
            p='.'.join(d.path); n=f'p{d.n}'
            pre={'expr':f'let {n} () = ','pat':f'let {n} q = match q with | ','type':f'let {n} (q : '}[d.mode]
            post={'expr':'','pat':' -> 0 | _ -> 1','type':['','<int>','<int, int>'][d.arity]+') = ()'}[d.mode]
            d.id=w.put(ind,pre+p+post)
            c=ind+len(pre); d.cols=[]
            for s in d.path: d.cols.append((c,c+len(s))); c+=len(s)+1
            d.start=ind+len(pre)
        else: raise Exception(k)

class Frag:
    def __init__(s,kind,path,ds,rec=False,auto=False): s.kind,s.path,s.ds,s.rec,s.auto=kind,path,ds,rec,auto; s.id=None
class File:
    def __init__(s,name,frags): s.name,s.frags=name,frags
    def write(s):
        w=Writer(s.name)
        for f in s.frags:
            if f.auto: w.put(0,'[<AutoOpen>]')
            f.id=w.put(0,f"{f.kind} {'rec ' if f.rec else ''}{'.'.join(f.path) if f.path else 'global'}")
            write(w,0,f.ds)
        s.text=w.text(); return s.text

# ---- evaluation ----
answers=None
def probe(e,d):
    m={'expr':lambda:expr(e,d.path),'pat':lambda:pattern(e,d.path),'type':lambda:type_name(e,d.path,d.arity)}[d.mode]()
    d.ans=m; d.env=e.copy() if KEEP else None
KEEP=False
def make_types(e,ts,hold):
    "entities of a group; `type W = X` is settled by hold(settle) once the group's names are in scope"
    out=[]
    for t in ts:
        x=Ent(t.kind,t.name,t.id,t.arity,t.auto,t.rqa,t.cases,t.sid,{f:t.id for f in t.fields},t.target)
        if t.kind=='abbrev':
            x.kind='abbrev'; x.target=None
            x.hidden=t.target
        out.append(x)
    return out
def settle(e,xs):                                       # TyconCoreAbbrevThatIsReallyAUnion
    for x in xs:
        if x.hidden is None: continue
        t=x.hidden; x.hidden=None
        if t in('System.Object','int','int list'):
            x.target={'System.Object':'class','int':'struct','int list':'union'}[t]; continue
        known=e.acc.get(t,[])
        if not known or t==x.name: x.kind='union'; x.cases=[t]; x.target=None
        else:
            r=type_name(e,[t],0); x.target=r[0][1]
            if x.target is x: x.target='union'
def elements(e,cont,ds):                                # TcModuleOrNamespaceElementsNonMutRec
    for d in ds:
        k=d.k
        if k=='types':
            xs=make_types(e,d.ts,None)
            if any(x.hidden for x in xs):
                pre=e.copy(); add_tycons(pre,xs,False); settle(pre,xs)
            cont.ents+=xs; add_tycons(e,xs,False)
        elif k=='exn': x=Ent('exn',d.name,d.id); cont.ents.append(x); add_tycons(e,[x],False); add_exn(e,x)
        elif k in('val','ap'):
            v=Val(d.name if k=='val' else '',d.id,k=='val' and d.lit,d.names if k=='ap' else (),d.fields if k=='val' else ())
            cont.vals.append(v); add_val(e,v)
        elif k=='module':
            if d.rec: mutrec(e,cont,[d])
            else:
                x=Ent('module',d.name,d.id,auto=d.auto,rqa=d.rqa); elements(e.copy(),x,d.ds)
                cont.ents.append(x); add_modules(e,[x],False)
        elif k=='open': d.res=do_open(e,d.path) if d.path[0]!='global' else do_open(e,d.path[1:],True)
        elif k=='opentype':
            r=d.res=type_name(e,d.path,d.arity)
            if r and r[0][1].arity!=d.arity: r=d.res=None
            if r: open_type(e,r[0][1])
        elif k=='alias':
            d.res=find_modules(e,d.path); ms=[m for m in d.res if m.kind=='module']
            if ms: add_abbrev(e,d.name,ms)
        elif k=='probe': probe(e,d)
    return e
def mutrec(e,cont,ds):                                  # TcModuleOrNamespaceElementsMutRec
    pend=[]
    def build(cont,ds):
        node=[]
        mods=[(d,Ent('module',d.name,d.id,auto=d.auto,rqa=d.rqa)) for d in ds if d.k=='module']
        cont.ents+=[x for _,x in mods]
        ts=[]
        for d in ds:
            if d.k=='types': ts+=make_types(None,d.ts,None)
            elif d.k=='exn': ts.append(Ent('exn',d.name,d.id))
        cont.ents+=ts
        vs=[Val(d.name if d.k=='val' else '',d.id,d.k=='val' and d.lit,d.names if d.k=='ap' else (),d.fields if d.k=='val' else ()) for d in ds if d.k in('val','ap')]
        cont.vals+=vs
        return (ds,[(x,build(x,d.ds)) for d,x in mods],ts,vs)
    tree=build(cont,ds)
    def envs(above,node,final,isdone):                  # TcMutRecDefns_ComputeEnvs, 1812
        ds,mods,ts,vs=node; e=above.copy()
        ms=[m for m,_ in mods]
        for m in ms: add_modules(e,[m],False)
        for d in ds:
            if d.k=='open': d.res=do_open(e,d.path) if d.path[0]!='global' else do_open(e,d.path[1:],True)
            if d.k=='opentype':
                r=d.res=type_name(e,d.path,d.arity)
                if r and r[0][1].arity!=d.arity: r=d.res=None
                if r: open_type(e,r[0][1])
        if ts: add_tycons(e,ts,False)
        for x in ts:
            if x.kind=='exn': add_exn(e,x)
        for m in ms: add_modules(e,[m],False)
        for d in ds:
            if d.k=='alias':
                d.res=find_modules(e,d.path); a=[m for m in d.res if m.kind=='module']
                if a: add_abbrev(e,d.name,a)
        if final:
            for v in reversed(vs): add_val(e,v)     # AddLocalVals folds back: the first declared is added last
        if not isdone: settle(e,ts)
        for m,n in mods: envs(e,n,final,isdone)
        if final:
            for d in ds:
                if d.k=='probe': probe(e,d)
        return e
    envs(e,tree,False,False)
    r=envs(e,tree,True,True)
    for k in Env.__slots__: setattr(e,k,getattr(r,k))
    return e
def merge(a,b):                                         # CombineCcuContentFragments
    for x in b.ents:
        y=sub(a,x.name) if x.kind=='ns' else None
        if y is not None and y.kind=='ns': merge(y,x)
        else: a.ents.append(x)
def evaluate(files,start=None):
    p=start.copy() if start else Env()
    for f in files:
        e=p.copy(); froot=Ent('ns','',None)
        for g in f.frags:
            path,ds=g.path,g.ds
            if g.kind=='module':
                path=g.path[:-1]; ds=[D('module',name=g.path[-1],auto=g.auto,rqa=False,rec=False,ds=g.ds)]; ds[0].id=g.id
            ns=e.copy()                                 # LocateEnv; ImplicitlyOpenOwnNamespace
            if path: do_open(ns,path)
            root=Ent('ns','',None); inner=root
            for n in path: x=Ent('ns',n,g.id); inner.ents.append(x); inner=x
            if g.rec:
                if path: add_root(ns,root)
                mutrec(ns,inner,ds)
            elif g.kind=='module':                      # the file's module: its environment at the end is the inside's
                x=Ent('module',ds[0].name,g.id,auto=g.auto); inner_e=elements(ns.copy(),x,g.ds); inner.ents.append(x)
                ns=inner_e
            else: elements(ns,inner,ds)
            if path: add_root(e,root)
            else: e=ns
            merge(froot,root)
        add_root(p,froot)
    return p

def probes(files):
    def go(ds):
        for d in ds:
            if d.k=='probe': yield d
            elif d.k=='module': yield from go(d.ds)
    for f in files:
        for g in f.frags: yield from go(g.ds)

def others(files):
    def go(ds):
        for d in ds:
            if d.k in('open','opentype','alias'): yield d
            elif d.k=='module': yield from go(d.ds)
    for f in files:
        for g in f.frags: yield from go(g.ds)

def rec_opens(files):
    def go(ds,rec):
        for d in ds:
            if d.k in('opentype','alias') and rec: yield d
            elif d.k=='module': yield from go(d.ds,rec or d.rec)
    for f in files:
        for g in f.frags: yield from go(g.ds,g.rec)

def compare(files,resp):
    """[(probe, verdict, ours, theirs)]; None if F# rejects a declaration"""
    ps={d.id:d for d in probes(files)}
    os_={d.id:d for d in others(files)}
    bad=[e for e in resp['Errors'] if (e['F'],e['L']) not in ps and (e['F'],e['L']) not in os_]
    if bad: return None,bad
    if any(d.k!='open' and not d.res for d in rec_opens(files)): return None,[{'Code':0,'M':'an unresolved open type or alias in a rec group'}]
    undefined={(e['F'],e['L']) for e in resp['Errors'] if e['Code'] in(39,33)}
    opens=[(d,'WRONG-open',d.res,[e['M'] for e in resp['Errors'] if (e['F'],e['L'])==k]) for k,d in os_.items() if (k in undefined)!=(not d.res)]
    by={}
    for u in resp['Uses']:
        k=(u['F'],u['L'])
        if k in ps and not u['Def']: by.setdefault(k,[]).append(u)
    out=[]
    for k,d in ps.items():
        us=by.get(k,[]); a=d.ans
        def at(i): return {((u['DF'],u['DL']),u['K'],u['N']) for u in us if u['E']==d.cols[i][1] and u['C'] in(d.start,d.cols[i][0]) and u['K']not in('ns',)}
        if a is None:
            got=[x for i in range(len(d.path)) for x in at(i) if x[1]!='mod']
            out.append((d,'ok-none' if not got else 'WRONG',None,got)); continue
        item,used,ents=a
        off=len(d.path)-0
        base=1 if d.path[0]=='global' else 0
        i=base+used-1
        got=at(i)
        if item[0]=='newdef':
            out.append((d,'ok-new' if not got else 'WRONG','new name',got)); continue
        want=decl_of(item)
        if item[0]=='member' and item[2] in item[1].statics: want=item[1].statics[item[2]]
        final={g for g in got if g[1]!='mod'}
        if item[0] in('ctor','types','bare'):
            x=strip(item[1]); want=x.id if x.kind!='abbrev' else None
            if any(g[0]==item[1].id and g[1] in('type','exnty') for g in got): out.append((d,'ok',item,got)); continue
            if want is None and any(g[1]in('ctor','type') and not g[0][0].startswith('f') for g in got): out.append((d,'ok',item,got)); continue
        kinds={'val':('val',),'exn':('exnty',),'case':('case',),'ap':('ap',),'member':('member','field'),'ctor':('ctor','type'),'types':('type','ctor'),'type':('type','exnty'),'bare':('type','ctor')}[item[0]]
        if any(g[0]==want and g[1] in kinds and (item[0]not in('case','ap') or g[2]==item[2]) for g in got): out.append((d,'ok',item,got))
        elif not final: out.append((d,'silent',item,got))
        else: out.append((d,'WRONG',item,got))
    return out+opens,None

class Oracle:
    def __init__(s):
        env=dict(os.environ); s.p=subprocess.Popen([env['D']+'/dotnet',env['W']+'/oracle-bin/oracle.dll'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,env=env)
    def ask(s,files,**kw):
        s.p.stdin.write(json.dumps({'id':0,'files':[{'name':f.name,'text':f.text} for f in files],**kw})+'\n'); s.p.stdin.flush()
        r=json.loads(s.p.stdout.readline())
        if 'Fail' in r: raise Exception(r['Fail'])
        return r

import copy as _c
def shrink(files,oracle,bad):
    """smaller projects while `bad(files)` holds; decls removed one at a time"""
    def slots(fs):
        for f in fs:
            yield fs,f
        for f in fs:
            for g in f.frags:
                yield f.frags,g
                st=[g.ds]
                while st:
                    ds=st.pop()
                    for d in ds:
                        yield ds,d
                        if d.k=='types':
                            for t in d.ts:
                                yield d.ts,t
                                for fld in('statics','cases','fields'):
                                    for x in getattr(t,fld): yield getattr(t,fld),x
                        if d.k=='module': st.append(d.ds)
    def clean(ds):
        for d in ds:
            for k in('ans','res','env'): d.__dict__.pop(k,None)
            if d.k=='module': clean(d.ds)
    prog=True
    while prog:
        prog=False; n=0
        while True:
            for f in files:
                for g in f.frags: clean(g.ds)
            fs=_c.deepcopy(files); sl=list(slots(fs))
            if n>=len(sl): break
            l,x=sl[n]
            for i,y in enumerate(l):
                if y is x: del l[i]; break
            ok=False
            try:
                if fs and all(f.frags for f in fs):
                    for f in fs: f.write()
                    ok=bad(fs)
            except Exception: ok=False
            if ok: files=fs; prog=True
            else: n+=1
    return files
def text(fs): return '\n'.join('// FILE: '+f.name+'\n'+f.text.rstrip() for f in fs)
