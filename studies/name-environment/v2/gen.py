"""Random projects about a few contested names."""
import random
from project import *
NAMES=['X','Y','Z']
class Gen:
    def __init__(s,seed,rec=0.12,priv=0.12):
        s.priv=priv; s.r=random.Random(seed); s.n=0; s.rec=rec; s.nsnames={}; s.known=[('N',),('M',)]
    def name(s): return s.r.choice(NAMES)
    def some(s,k=None):
        k=k or s.r.randint(1,3); return s.r.sample(NAMES,min(k,3))
    def type_(s,name):
        r=s.r; k=r.choices(['class','noctor','iface','record','srecord','union','enum','abbrev'],[5,1,1,2,1,5,2,3])[0]
        ar=r.choices([0,1,2],[6,2,1])[0] if k in('class','noctor','iface','record','union') else 0
        t=T(k,name,ar)
        if k=='class': t.statics=s.some() if r.random()<.6 else []; t.auto=ar==0 and bool(t.statics) and r.random()<.15
        if k in('union','enum'): t.cases=s.some(); t.rqa=k=='union' and r.random()<.2
        if k in('record','srecord'): t.fields=s.some()
        if k=='abbrev': t.target=r.choice(['System.Object','int','int list']+NAMES*2)
        t.priv=r.random()<s.priv; t.rpriv=k=='union' and not t.priv and r.random()<s.priv
        return t
    def decls(s,where,depth,taken=None,rec=False):
        """`where`: 'ns' or 'module'. taken: names already declared in this container, by class."""
        r=s.r; ds=[]; taken=taken if taken is not None else {}
        ty,mo,va=taken.setdefault('t',set()),taken.setdefault('m',set()),set()
        n=r.randint(1,4 if depth else 6); opens=[]; before={x[0] if x[0]!='exn' else x[1] for x in ty} if where=='ns' else set()
        for _ in range(n):
            k=r.choices(['types','exn','val','ap','module','open','opentype','alias','probe'],[6,1.5,4 if where=='module' else 0,1 if where=='module' else 0,5 if depth<3 else 0,4,1,1,4])[0]
            if k=='types':
                ts=[]
                for _ in range(r.choices([1,2],[5,1])[0]):
                    t=s.type_(s.name())
                    if t.name in taken.get('sub',()) or (t.name,t.arity) in ty or ('exn',t.name) in ty or (where=='ns' and t.name in mo): continue
                    ty.add((t.name,t.arity)); ts.append(t)
                if ts: ds.append(D('types',ts=ts))
            elif k=='exn':
                nm=s.name()
                if nm in taken.get('sub',()) or any(x==nm or y==nm for x,y in ty) or (where=='ns' and nm in mo) or nm in mo: continue
                ty.add(('exn',nm)); ds.append(D('exn',name=nm,priv=r.random()<s.priv))
            elif k=='val':
                nm=s.name()
                if nm in va: continue
                va.add(nm); lit=r.random()<.2
                ds.append(D('val',name=nm,lit=lit,fields=[] if lit or r.random()<.5 else s.some(),priv=r.random()<s.priv))
            elif k=='ap':
                ns=s.some(r.randint(1,2))
                key='|'+'|'.join(ns)
                if key in va: continue
                va.add(key); ds.append(D('ap',names=ns,priv=r.random()<s.priv))
            elif k=='module':
                nm=s.name()
                if nm in mo or ('exn',nm) in ty or nm in before or nm in taken.get('sub',()): continue
                mo.add(nm); isrec=not rec and r.random()<s.rec
                ds.append(D('module',name=nm,priv=r.random()<s.priv,auto=r.random()<.35,rqa=False,rec=isrec,ds=s.decls('module',depth+1,rec=rec or isrec)))
            elif k=='open': opens.append(D('open',path=s.path())) if rec else ds.append(D('open',path=s.path()))
            elif k=='opentype': opens.append(D('opentype',path=[s.name() for _ in range(r.randint(1,2))],arity=0)) if rec else ds.append(D('opentype',path=[s.name() for _ in range(r.randint(1,2))],arity=0))
            elif k=='alias' and where=='module':
                if rec: continue
                nm=s.name()
                ds.append(D('alias',name=nm,path=s.path()))
            elif k=='probe': ds+=s.probes(where)
        ds+=s.probes(where)
        return opens+ds
    def path(s):
        r=s.r
        if r.random()<.5: return list(r.choice(s.known))
        p=[r.choice(['N','M']+NAMES*2)]
        while r.random()<.45 and len(p)<3: p.append(s.name())
        return p
    def probes(s,where):
        r=s.r; out=[]
        for _ in range(r.randint(2,5)):
            m=r.choices(['expr','pat','type'],[5,3,3])[0]
            l=r.choices([1,2,3,4],[4,6,3,.5])[0]
            p=[r.choice(NAMES*3+['N','M']) if l>1 else s.name()]+[s.name() for _ in range(l-1)]
            if r.random()<.06 and l>1: p=['global']+p
            s.n+=1; out.append(D('probe',mode=m,path=p,arity=r.choices([0,1,2],[6,2,1])[0] if m=='type' else 0,n=s.n))
        if where=='ns': s.n+=1; return [D('module',name=f'Probe{s.n}',auto=False,rqa=False,rec=False,ds=out)]
        return out
    def project(s):
        r=s.r; fs=[]
        for i in range(r.randint(2,4)):
            fr=[]; kind=r.choices(['ns','module'],[3,2])[0]
            if kind=='module':
                p=r.choice([[f'F{i}'],[s.name()],['N',s.name()],['M',s.name()],['N',s.name(),s.name()]])
                if s.clash(p,'module'): p=[f'F{i}']
                s.known.append(tuple(p))
                rec=r.random()<s.rec
                fr.append(Frag('module',p,s.decls('module',0,rec=rec),rec,auto=r.random()<.25))
            else:
                for _ in range(r.randint(1,2)):
                    p=r.choice([['N'],['M'],['N'],['N',s.name()],['M','N'],[s.name()],[]])
                    if p and s.clash(p,'ns'): p=['N']
                    if p: s.known.append(tuple(p))
                    rec=bool(p) and r.random()<s.rec
                    fr.append(Frag('namespace',p,s.decls('ns',0,s.nsnames.setdefault(tuple(p),{}),rec=rec),rec))
            fs.append(File(f'f{i}.fs',fr))
        for f in fs: f.write()
        return fs
    def clash(s,p,kind):
        "names a namespace path or a module would share with what is already there"
        if kind=='ns':
            for i in range(1,len(p)): s.nsnames.setdefault(tuple(p[:i]),{}).setdefault('sub',set()).add(p[i])
        else:
            for i in range(1,len(p)-1): s.nsnames.setdefault(tuple(p[:i]),{}).setdefault('sub',set()).add(p[i])
        for i in range(1,len(p)+(kind=='ns')):
            t=s.nsnames.setdefault(tuple(p[:i-1]),{}) if i>0 else {}
            nm=p[i-1]
            if nm in t.setdefault('m',set()) or any(nm in x for x in t.setdefault('t',set())): return True
        if kind=='module':
            t=s.nsnames.setdefault(tuple(p[:-1]),{})
            if p[-1] in t.setdefault('m',set()) or any(p[-1] in x for x in t.setdefault('t',set())) or tuple(p) in s.nsnames: return True
            t['m'].add(p[-1])
        return False
if __name__=='__main__':
    import sys,time,collections
    a,b=int(sys.argv[1]),int(sys.argv[2]); show=int(sys.argv[3]) if len(sys.argv)>3 else 3
    o=Oracle(); c=collections.Counter(); t0=time.time(); shown=0; seen=set(); rej=collections.Counter()
    for seed in range(a,b):
        fs=Gen(seed).project(); evaluate(fs)
        resp=o.ask(fs); out,bad=compare(fs,resp)
        if out is None:
            c['rejected']+=1
            for e in bad[:1]: rej[(e['Code'],e['M'][:70])]+=1
            continue
        c['projects']+=1
        if seed%100==99: print(seed,dict(c),flush=True)
        for d,v,ours,got in out:
            c[v]+=1; c[v+' '+(d.mode if d.k=='probe' else d.k)]+=1
            if v=='silent':
                c['silent '+d.mode+' '+ours[0]]+=1
                if (d.mode,ours[0]) not in seen: seen.add((d.mode,ours[0])); print('silent',seed,d.id,d.mode,'.'.join(d.path),d.arity,ours,[ (e['Code'],e['M'][:100]) for e in resp['Errors'] if (e['F'],e['L'])==d.id])
            if v.startswith('WRONG') and shown<show:
                shown+=1; key=(v,getattr(d,'mode',d.k))
                def bad(fs):
                    evaluate(fs); o2,b2=compare(fs,o.ask(fs))
                    return o2 is not None and any((v2,getattr(d2,'mode',d2.k))==key for d2,v2,_,_ in o2)
                fs2=shrink(fs,o,bad); evaluate(fs2); o2,_=compare(fs2,o.ask(fs2))
                print(f'=== seed {seed}'); print(text(fs2))
                for d2,v2,m,f in o2:
                    if v2.startswith('WRONG'): print('   ',d2.id,'model',m[:2] if m and isinstance(m,tuple) else m,'| F#',f)
    print(dict(c)); print(rej.most_common(8)); print('%.1fs'%(time.time()-t0))
