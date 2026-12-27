"""Random projects in which some files have a signature that leaves things out."""
import sys,time,collections,random,copy
from project import *
import project
from gen import Gen
import copy as cp
def sig_decls(ds,r):
    out=[]
    for d in ds:
        if d.k=='probe' or (d.k=='module' and d.name.startswith('Probe')): continue
        if d.k in('types','exn','val','ap','module') and r.random()<.25: continue
        d=cp.copy(d)
        if d.k=='module': d.ds=sig_decls(d.ds,r); d.auto=d.auto and r.random()<.85
        if d.k=='types': d.ts=[cp.copy(t) for t in d.ts if r.random()<.9]; 
        if d.k=='types':
            for t in d.ts: t.sid={}
            if not d.ts: continue
        out.append(d)
    return out
def write_sig(w,ind,ds):
    for d in ds:
        if d.k=='types':
            for i,t in enumerate(d.ts):
                if t.kind=='class':
                    kw='type' if i==0 else 'and'; at=['Class']+(['AutoOpen'] if t.auto else [])
                    if kw=='type': w.put(ind,'[<'+'; '.join(at)+'>]')
                    else: kw='and [<'+'; '.join(at)+'>]'
                    t.id=w.put(ind,f"{kw} {'private ' if t.priv else ''}{t.name}{TV[t.arity]} ="); w.put(ind+4,f"new : unit -> {t.name}{TV[t.arity]}")
                    for s in t.statics: t.sid[s]=w.put(ind+4,f'static member {s} : int')
                else: write_type(w,ind,t,'type' if i==0 else 'and')
        elif d.k=='val':
            if d.lit: w.put(ind,'[<Literal>]')
            d.id=w.put(ind,f"val {'private ' if d.priv else ''}{d.name} : "+('{| '+'; '.join(f'{f} : int' for f in d.fields)+' |}' if d.fields else 'int')+(' = 1' if d.lit else ''))
        elif d.k=='ap': d.id=w.put(ind,f"val {'private ' if d.priv else ''}(|{'|'.join(d.names)}|) : int -> "+('unit' if len(d.names)==1 else 'Choice<'+', '.join(['unit']*len(d.names))+'>'))
        elif d.k=='module':
            at=[a for a,b in (('AutoOpen',d.auto),('RequireQualifiedAccess',d.rqa)) if b]
            if at: w.put(ind,'[<'+'; '.join(at)+'>]')
            d.id=w.put(ind,f"module {'private ' if d.priv else ''}{d.name} =")
            if not d.ds: w.put(ind+4,'begin end')
            write_sig(w,ind+4,d.ds)
        else: write(w,ind,[d])
def sig_of(f,r):
    s=File(f.name+'i',[Frag(g.kind,g.path,sig_decls(g.ds,r),False,g.auto) for g in f.frags]); w=Writer(s.name)
    for g in s.frags:
        if g.auto: w.put(0,'[<AutoOpen>]')
        g.id=w.put(0,f"{g.kind} {'.'.join(g.path) if g.path else 'global'}"); write_sig(w,0,g.ds)
    s.text=w.text(); return s
def evaluate_with(files,sigs):
    "a file with a signature gives later files its signature's tree; it is itself checked without it"
    p=Env()
    for f in files:
        s=sigs.get(f.name)
        if s is None: p=evaluate([f],p); continue
        after=evaluate([s],p); evaluate([f],p); p=after
if __name__=='__main__':
    a,b=int(sys.argv[1]),int(sys.argv[2]); o=Oracle(); c=collections.Counter(); shown=0; t=time.time(); rej=collections.Counter()
    for seed in range(a,b):
        r=random.Random(seed); fs=Gen(seed,rec=0,priv=.05).project(); sigs={f.name:sig_of(f,r) for f in fs if r.random()<.6}
        # what doesn't resolve is an error in a signature: take it out (the implementation keeps it)
        evaluate_with(fs,sigs)
        def drop(ds):
            ds=[d for d in ds if not (d.k in('open','opentype','alias') and not getattr(d,'res',None))]
            for d in ds:
                if d.k=='module': d.ds=drop(d.ds)
            return ds
        for s in sigs.values():
            for g in s.frags: g.ds=drop(g.ds)
            w=Writer(s.name)
            for g in s.frags:
                if g.auto: w.put(0,'[<AutoOpen>]')
                g.id=w.put(0,f"{g.kind} {'.'.join(g.path) if g.path else 'global'}"); write_sig(w,0,g.ds)
            s.text=w.text()
        evaluate_with(fs,sigs)
        allf=[x for f in fs for x in ([sigs[f.name]] if f.name in sigs else [])+[f]]
        resp=o.ask(allf); out,bad=compare(fs,resp)
        if out is None: c['rejected']+=1; rej[(bad[0]['Code'],bad[0]['M'][:70])]+=1; continue
        c['projects']+=1; c['signatures']+=len(sigs)
        for d,v,ours,got in out:
            c[v]+=1
            if v=='ok': i=decl_of(ours); c['ok, declared in a signature']+=bool(i and i[0].endswith('i'))
            if v.startswith('WRONG') and shown<3:
                shown+=1; print('seed',seed,v,d.id,getattr(d,'mode',d.k),'.'.join(d.path),'| model',ours[:2] if ours else ours,'| F#',got)
                if shown==1: print(text(allf))
    for k in sorted(c): print(f'{c[k]:7} {k}')
    print(rej.most_common(8)); print('%.1fs'%(time.time()-t))
