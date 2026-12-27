"""FSharp.Core and the framework, folded in import order, against the environment F# holds: every key of every table."""
import sys,json,os,collections,subprocess,time
import model; from model import *
from project import Oracle
class O2(Oracle):
    def __init__(s):
        env=dict(os.environ); s.p=subprocess.Popen([env['D']+'/dotnet',env['W']+'/oracle2-bin/oracle.dll'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,env=env)
def ent(j):
    k=j['K']; kind=k if k in('ns','module','exn') else 'union' if j['Cases'] else 'record' if j['Fields'] else 'class'
    e=Ent(kind,j['N'],j['Id'],j['Ar'],j['Auto'],j['Rqa'],j['Cases'],(),{f:j['Id'] for f in j['Fields']})
    e.racc=None; e.hidden=j['Ctor'] and k not in('ns','module')
    e.ents=[ent(x) for x in j['Ents']]
    e.vals=[Val(v['N'],v['Id'],v['Lit'],v['Ap']) for v in j['Vals']]
    for v,w in zip(e.vals,j['Vals']): v.name=w['N']
    return e
model.constructible=lambda t: bool(t.hidden)
def add_val(e,v):
    e.unq[v.name]=('val',v)
    for c in v.ap: e.pat[c]=('ap',v,c)
    if v.lit: e.pat[v.name]=('val',v)
model.add_val=add_val
def root_of(a):
    r=Ent('ns','',None)
    for x in a['Roots']:
        m=r
        for n in ([p for p in x['Ns'].split('.') if p] if x['E']['K']!='ns' else []):
            s=sub(m,n)
            if s is None: s=Ent('ns',n,n+'@'+a['Name']); m.ents.append(s)
            m=s
        m.ents.append(ent(x['E']))
    return r
def logical(m,n): return next((x for x in m.ents if x.id.rsplit('@',1)[0]==n),None)
def base(tree,order=None):
    e=Env()
    for a in tree:
        r=root_of(a); add_root(e,r)
        autos=[(p.split('.'),False) for p in a['AutoOpens']]
        if a['Name']=='FSharp.Core': autos=[(['Microsoft'],True)]+autos
        for p,root in autos:
            m=r
            for n in p: m=m and logical(m,n)
            if m: add_contents(e,m,root)
            else: print('  not found:',a['Name'],p)
    return e
def render(e):
    I=lambda i:{'val':lambda:'val '+i[1].id,'exn':lambda:'exn '+i[1].id,'case':lambda:'case '+i[1].id,'ap':lambda:'ap '+i[1].id,'types':lambda:'types '+','.join(t.id for t in i[1]),'member':lambda:'member'}[i[0]]()
    return {'Unqualified':{k:I(v) for k,v in e.unq.items()},'Pattern':{k:I(v) for k,v in e.pat.items()},'Modules':{k:[x.id for x in v] for k,v in e.mods.items()},'RootModules':{k:[x.id for x in v] for k,v in e.fqmods.items()},
      'Types':{k:[x.id for x in v] for k,v in e.acc.items()},'TypesByArity':{f'{k}`{a}':v.id for (k,a),v in e.ar.items()},'Fields':{k:[x.id for x in v] for k,v in e.labels.items()}}
def theirs(T):
    def I(s):
        k,_,r=s.partition(' ')
        if k in('val','ap'): return k+' '+r.rsplit('@',1)[1]
        if k=='case': return 'case '+r.split(' of ',1)[1]
        return s
    one=lambda t:{x['Key']:I(x['Items'][0]) for x in t}; many=lambda t:{x['Key']:x['Items'] for x in t if x['Items']}
    return {'Unqualified':one(T['Unqualified']),'Pattern':one(T['Pattern']),'Modules':many(T['Modules']),'RootModules':many(T['RootModules']),
      'Types':{k:v for k,v in many(T['Types']).items() if '`' not in k},'TypesByArity':{x['Key']:x['Items'][0] for x in T['TypesByArity']},'Fields':many(T['Fields'])}
OPENS=[[],['System'],['System','System.IO','System.Collections.Generic','System.Linq'],['System.Collections.Generic','Microsoft.FSharp.Collections'],['FSharp.Control','System.Threading','System.Threading.Tasks','FSharp.Quotations','FSharp.Data.UnitSystems.SI']]
if __name__=='__main__':
    class F: pass
    fs=[]; env=[]
    for i,o in enumerate(OPENS):
        f=F(); f.name=f'a{i}.fs'; f.text=f'module A{i}\n'+''.join(f'open {x}\n' for x in o)+'let probe = id 1\n'; fs.append(f); env.append({'file':f.name,'line':len(o)+2})
    t=time.time(); r=O2().ask(fs,env=env,names=[],tree=True); print('F# %.1fs'%(time.time()-t), r['Errors'])
    print('import order:',[a['Name'] for a in r['Tree']][:6],'… ',len(r['Tree']))
    b=base(r['Tree']); own=0
    for i,(o,got) in enumerate(zip(OPENS,r['Envs'])):
        e=b.copy()
        for x in o: do_open(e,x.split('.'))
        m,f=render(e),theirs(got['Tables']); print('opens',o)
        for k in m:
            for n in list(f[k]):                    # what the earlier files of this test add
                if n in('probe',) or (n[:1]=='A' and n[1:].isdigit()): del f[k][n]
            only_m=[n for n in m[k] if n not in f[k]]; only_f=[n for n in f[k] if n not in m[k]]; diff=[n for n in m[k] if n in f[k] and m[k][n]!=f[k][n]]
            print(f"   {k:13} keys in both {len(set(m[k])&set(f[k])):5}  equal {len(set(m[k])&set(f[k]))-len(diff):5}  differ {len(diff):3}  only model {len(only_m):3}  only F# {len(only_f):3}",
                  [(n,'missing from the tree',[x for x in f[k][n] if x not in m[k][n]],'same order otherwise',[x for x in f[k][n] if x in m[k][n]]==m[k][n]) for n in diff] if diff else '', only_m[:4], only_f[:4])
