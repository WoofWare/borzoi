"""The environment itself, table by table, against the one that F# held at a probe (captured by reflection)."""
import sys,time,collections,random
import project
from project import *
from gen import Gen
project.KEEP=True
at=lambda x: '%s:%d'%x.id
def item(i):
    k=i[0]
    if k=='val': return ('val',at(i[1]))
    if k=='exn': return ('exn',at(i[1]))
    if k=='case': return ('case',at(i[1]))
    if k=='ap': return ('ap',at(i[1]))
    if k=='types': return ('types',)+tuple(at(t) for t in i[1])
    return ('member',)
def theirs(s):
    k,_,r=s.partition(' ')
    if k in('val','exn'): return (k,r.rsplit('@',1)[1])
    if k in('case','ap'): return (k,r.rsplit('@',1)[1])
    if k=='types': return ('types',)+tuple(x.rsplit('@',1)[1] for x in r.split(','))
    return ('member',)
def tables(e,names):
    pos=lambda l:[at(x) if x.kind!='ns' else 'ns' for x in l]
    return {'Unqualified':{n:item(e.unq[n]) for n in names if n in e.unq},'Pattern':{n:item(e.pat[n]) for n in names if n in e.pat},
      'Modules':{n:pos(e.mods[n]) for n in names if e.mods.get(n)},'RootModules':{n:pos(e.fqmods[n]) for n in names if e.fqmods.get(n)},
      'Types':{n:[at(t) for t in e.acc[n]] for n in names if e.acc.get(n)},
      'TypesByArity':{f'{n}`{a}':at(t) for (n,a),t in e.ar.items() if n in names},
      'Fields':{n:[at(t) for t in e.labels[n]] for n in names if e.labels.get(n)}}
def fcs(T,nsid):
    q=lambda s:s.rsplit('@',1)[1]
    r=lambda l:['ns' if q(s) in nsid else q(s) for s in l]
    return {'Unqualified':{x['Key']:theirs(x['Items'][0]) for x in T['Unqualified']},'Pattern':{x['Key']:theirs(x['Items'][0]) for x in T['Pattern']},
      'Modules':{x['Key']:r(x['Items']) for x in T['Modules'] if x['Items']},'RootModules':{x['Key']:r(x['Items']) for x in T['RootModules'] if x['Items']},
      'Types':{x['Key']:[q(s) for s in x['Items']] for x in T['Types'] if x['Items'] and '`' not in x['Key']},
      'TypesByArity':{x['Key']:q(x['Items'][0]) for x in T['TypesByArity']},'Fields':{x['Key']:[q(s) for s in x['Items']] for x in T['Fields'] if x['Items']}}
if __name__=='__main__':
    a,b=int(sys.argv[1]),int(sys.argv[2]); o=Oracle(); c=collections.Counter(); shown=0; t=time.time(); names=['X','Y','Z','N','M']
    for seed in range(a,b):
        fs=Gen(seed).project(); evaluate(fs); r=random.Random(seed)
        ps=[d for d in probes(fs) if d.mode=='expr' and d.ans is not None]
        if not ps: continue
        ps=r.sample(ps,min(4,len(ps)))
        resp=o.ask(fs,env=[{'file':d.id[0],'line':d.id[1]} for d in ps],names=names)
        out,bad=compare(fs,resp)
        if out is None: c['rejected']+=1; continue
        nsid={'%s:%d'%g.id for f in fs for g in f.frags if g.kind=='namespace' or len(g.path)>1}
        for d,e in zip(ps,resp['Envs']):
            if not isinstance(e['Tables'],dict): c['no environment captured']+=1; continue
            m,f=tables(d.env,names),fcs(e['Tables'],nsid)
            for k in('Modules','RootModules'): m[k]={n:['ns' if x in nsid else x for x in l] for n,l in m[k].items()}; c['environments']+=1
            for k in m:
                ok=m[k]==f[k]; c[k+(' equal' if ok else ' DIFFERS')]+=1; c['entries']+=len(f[k])
                if not ok and shown<3:
                    shown+=1; print('seed',seed,d.id,k); print('  model',m[k]); print('  F#   ',f[k])
    for k in sorted(c): print(f'{c[k]:7} {k}')
    print('%.1fs'%(time.time()-t))
