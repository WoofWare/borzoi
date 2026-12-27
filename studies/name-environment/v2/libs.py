"""Random projects that reference two random libraries, compiled to DLLs, with assembly-level AutoOpens."""
import sys,time,collections,random,os
from project import *
import project,model
from gen import Gen
W=os.environ['W']
def paths(files):
    out=[]
    for f in files:
        for g in f.frags:
            if g.path: out.append(tuple(g.path))
            for d in g.ds:
                if d.k=='module' and not d.priv and g.path: out.append(tuple(g.path)+(d.name,))
    return out
if __name__=='__main__':
    a,b=int(sys.argv[1]),int(sys.argv[2]); o=Oracle(); c=collections.Counter(); shown=0; t=time.time(); rej=collections.Counter()
    for seed in range(a,b):
        r=random.Random(seed); libs=[]; p=Env(); known=[]; bad=False
        for i in (0,1):
            fs=Gen(seed*10+i+1,priv=.08).project()
            for f in fs: f.name=f'l{i}{f.name}'; f.write()
            aut=[x for x in paths(fs)]; r.shuffle(aut); aut=aut[:r.choice([0,1,1,2])]
            last=File(f'l{i}auto.fs',[]); last.text=f'module AutoOpens{i}\n'+''.join(f'[<assembly: AutoOpen("{".".join(x)}")>]\n' for x in aut)+'do ()\n'
            out=f'{W}/libs/lib{seed%50}_{i}.dll'; os.makedirs(W+'/libs',exist_ok=True)
            # probes in a library have errors: leave them out
            def strip_(ds): return [d for d in ds if d.k!='probe' and not (d.k=='module' and d.name.startswith('Probe'))]
            def clean(ds):
                ds=strip_(ds)
                for d in ds:
                    if d.k=='module': d.ds=clean(d.ds)
                return ds
            for f in fs:
                for g in f.frags: g.ds=clean(g.ds)
                f.write()
            evaluate(fs)
            # an open that finds nothing is an error in a library
            def drop(ds):
                ds=[d for d in ds if not (d.k in('open','opentype','alias') and not getattr(d,'res',None))]
                for d in ds:
                    if d.k=='module': d.ds=drop(d.ds)
                return ds
            for _ in range(3):
                for f in fs:
                    for g in f.frags: g.ds=drop(g.ds)
                    f.write()
                evaluate(fs)
            resp=o.ask(fs+[last],compile=out)
            if resp['Errors']: bad=True; rej[resp['Errors'][0][:110]]+=1; break
            libs.append((fs,aut,out)); known+=paths(fs)
        if bad: c['library rejected']+=1; continue
        for fs,aut,_ in libs: library(p,fs,aut)
        g=Gen(seed*10+3); g.known+=known
        fs=g.project(); evaluate(fs,p)
        resp=o.ask(fs,refs=[x[2] for x in libs]); out,badd=compare(fs,resp)
        if out is None: c['rejected']+=1; rej[(badd[0]['Code'],badd[0]['M'][:80])]+=1; continue
        c['projects']+=1
        for d,v,ours,got in out:
            c[v]+=1; c[v+' '+(d.mode if d.k=='probe' else d.k)]+=1
            if ours and isinstance(ours,tuple) and v=='ok':
                i=decl_of(ours); c['ok, in a library']+=bool(i and i[0].startswith('l'))
            if v.startswith('WRONG') and shown<4:
                shown+=1; print('seed',seed,v,d.id,getattr(d,'mode',d.k),'.'.join(d.path),'| model',ours[:2] if ours else ours,'| F#',got)
                json.dump({'libs':[[[f.name,f.text] for f in x[0]]+[['autos',x[1]]] for x in libs],'files':[[f.name,f.text] for f in fs]},open(f'{W}/t/lib-{seed}.json','w'),indent=1)
        if seed%20==19: print(seed,dict(c),flush=True)
    for k in sorted(c): print(f'{c[k]:7} {k}')
    print(rej.most_common(6)); print('%.1fs'%(time.time()-t))
