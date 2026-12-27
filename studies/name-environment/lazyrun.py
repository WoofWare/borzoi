"""Two properties of the log, with no compiler in the loop:
  (1) with everything known, the log and the tables give the same answer for every probe;
  (2) with random things hidden behind marks, every answer that is still given is the one with everything known."""
import importlib.util, random, sys, time, collections, copy
import project, model, lazyenv as L
from gen import Gen
sp=importlib.util.spec_from_file_location('plazy',project.__file__); P=importlib.util.module_from_spec(sp); sp.loader.exec_module(P)
class LE:
    __slots__=('log',)
    def __init__(s): s.log=L.Log()
    def copy(s): e=LE(); e.log=s.log; return e
    def scan(s,*a): return s.log.scan(*a)
def push(e,*x): e.log=e.log.add(*x)
P.Env=LE
P.add_val=lambda e,v: push(e,'val',v)
P.add_exn=lambda e,x: push(e,'exn',x)
P.add_tycons=lambda e,ts,root: push(e,'rtypes' if root else 'types',ts)
P.add_modules=lambda e,ms,root: push(e,'rmods' if root else 'mods',ms) if ms else None
P.add_abbrev=lambda e,n,ms: push(e,'alias',list(ms),n)
def add_root(e,root):
    P.add_modules(e,[x for x in root.ents if x.container],True)
    ts=[x for x in root.ents if not x.container]
    if ts: P.add_tycons(e,ts,True)
    if root.hidden: push(e,'unknown',None)
P.add_root=add_root
def do_open(e,path,fq=False):
    ms,more=L.find_modules(e,path,fq)
    for m in reversed(ms): push(e,'contents',m)
    if more: push(e,'unknown',None)
    return ms
P.do_open=do_open
def fm(e,path,fq=False):
    ms,more=L.find_modules(e,path,fq)
    return ms+([UNKMOD] if more else [])
UNKMOD=model.Ent('module','?',None); UNKMOD.hidden=True
P.find_modules=fm
P.open_type=lambda e,t: push(e,'opentype',model.strip(t))
P.expr=L.expr; P.pattern=L.pattern
def type_name(e,path,arity=0,fq=False): return L.type_name(e,path,arity,fq)
P.type_name=type_name
def probe(e,d):
    f={'expr':lambda:L.expr(e,d.path),'pat':lambda:L.pattern(e,d.path),'type':lambda:L.type_name(e,d.path,d.arity)}[d.mode]
    try: d.lazy=f()
    except L.Decline: d.lazy='decline'
P.probe=probe
def settle(e,xs):
    for x in xs:
        t=x.hidden
        if t is None or t is True: continue
        x.hidden=None
        if t in('System.Object','int','int list'): x.target={'System.Object':'class','int':'struct','int list':'union'}[t]; continue
        try:
            known=next(iter(L.known(e.scan('acc',t))),None)
            if known is None or t==x.name: x.kind='union'; x.cases=[t]; x.target=None
            else:
                x.target=L.type_name(e,[t],0)[0][1]
                if x.target is x: x.target='union'
        except L.Decline: x.target='union'; x.hidden=True
P.settle=settle
def opentype_safe(e,path,arity):
    try: return L.type_name(e,path,arity)
    except L.Decline: push(e,'unknown',None); return None
src=open(project.__file__).read()
# `open type` of a name that may be hidden may bring anything
import types as _t
P.elements=None
code=src.replace("r=d.res=type_name(e,d.path,d.arity)","r=d.res=opentype_safe(e,d.path,d.arity)")
ns=P.__dict__; keep={k:ns[k] for k in('Env','add_val','add_exn','add_tycons','add_modules','add_abbrev','add_root','do_open','find_modules','open_type','expr','pattern','type_name','probe','settle')}
exec(compile(code,'plazy','exec'),ns); ns.update(keep); ns['opentype_safe']=opentype_safe
# hidden types: anything may be in them
_u,_p=L.t_unq,L.t_pat
def t_unq(t,n):
    if t.hidden: yield L.UNK
    yield from _u(t,n)
def t_pat(t,n):
    if t.hidden: yield L.UNK
    yield from _p(t,n)
L.t_unq,L.t_pat=t_unq,t_pat
_c=L.constructible
HIDE=None
def mask(m,r,p):
    "a copy of a container with things left out and marked"
    x=copy.copy(m); x.ents=[]; x.vals=list(m.vals); hide=r.random()<p
    for y in m.ents:
        if y.container: x.ents.append(mask(y,r,p))
        elif r.random()<p*.5 and y.kind in('class','union') :
            z=copy.copy(y); z.hidden=True; z.statics={}; z.cases=[c for c in y.cases if r.random()<.5]; x.ents.append(z)
        else: x.ents.append(y)
    if hide:
        x.hidden=True
        x.ents=[y for y in x.ents if r.random()<.6]; x.vals=[v for v in x.vals if r.random()<.6]
    return x
_merge_root=P.add_root
def run(fs,r=None,p=0):
    P_add=ns['add_root']
    if r is not None:
        def masked(e,root):
            if e is masked.project: root=mask(root,r,p)
            return add_root(e,root)
        masked.project=None
        ns['add_root']=masked; ns['Env']=lambda: setattr(masked,'project',LE()) or masked.project
        ns['Env'].__dict__['__slots__']=('log',)
    try: ns['evaluate'](fs)
    finally: ns['add_root']=P_add; ns['Env']=LE
def same(a,b):
    if a is None or b is None: return a is b
    if a[1]!=b[1]: return False
    x,y=a[0],b[0]
    if x[0]=='newdef' or y[0]=='newdef': return x[0]==y[0]
    k=lambda i:{'types':'ctor'}.get(i[0],i[0])
    return k(x)==k(y) and model.decl_of(x)==model.decl_of(y) and (x[2:]==y[2:] or x[0] in('ctor','types','type','bare'))
if __name__=='__main__':
    a,b=int(sys.argv[1]),int(sys.argv[2]); c=collections.Counter(); t=time.time(); shown=0
    for seed in range(a,b):
        fs=Gen(seed).project()
        try: project.evaluate(fs)
        except RecursionError: c['skipped']+=1; continue
        truth={d.id:d.ans for d in project.probes(fs)}
        run(fs); c['projects']+=1
        for d in project.probes(fs):
            ok=d.lazy!='decline' and same(truth[d.id],d.lazy); c['log = tables' if ok else 'LOG DIFFERS']+=1
            if not ok and shown<3: shown+=1; print('differs',seed,d.id,d.mode,'.'.join(d.path),truth[d.id],d.lazy); 0
        for p in (.1,.3):
            r=random.Random(seed*7+int(p*10)); run(fs,r,p)
            for d in project.probes(fs):
                w=truth[d.id]
                if d.lazy=='decline': c[f'hidden {p}: declined']+=1
                elif same(w,d.lazy): c[f'hidden {p}: same']+=1; c[f'hidden {p}: same and an answer']+=w is not None and w[0][0]!='newdef'
                else:
                    c[f'hidden {p}: WRONG']+=1
                    if shown<3: shown+=1; print('WRONG',seed,p,d.id,d.mode,'.'.join(d.path),w,d.lazy); 0
    for k in sorted(c): print(f'{c[k]:9} {k}')
    print('%.1fs'%(time.time()-t))
