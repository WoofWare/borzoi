"""A small reference implementation of F#'s name environment, for the declarations below.
Entities, the additions (which F# function each copies is named beside it) and the path readers.
Every declaration has an id `(file, line)`, which is what answers are compared by."""
from copy import copy

class Ent:
    """kind: ns module class noctor iface record srecord union enum exn abbrev"""
    __slots__='kind name arity id auto rqa ents vals cases statics fields target private suffix hidden acc racc'.split()
    def __init__(s,kind,name,id,arity=0,auto=False,rqa=False,cases=(),statics=(),fields=(),target=None,private=False):
        s.kind,s.name,s.id,s.arity,s.auto,s.rqa=kind,name,id,arity,auto,rqa
        s.cases,s.statics,s.fields,s.target=list(cases),dict(statics),dict(fields),target
        s.ents,s.vals=[],[]; s.private=private; s.hidden=None; s.acc=(); s.racc=None
    def __repr__(s): return f'{s.kind} {s.name}@{s.id}'
    @property
    def container(s): return s.kind in('ns','module')

class Val:
    __slots__='name id lit ap fields acc'.split()
    def __init__(s,name,id,lit=False,ap=(),fields=()): s.name,s.id,s.lit,s.ap,s.fields=name,id,lit,list(ap),list(fields); s.acc=()
    def __repr__(s): return f'val {s.name}@{s.id}'

def strip(t):
    "what an abbreviation stands for"
    n=0
    while t.kind=='abbrev' and isinstance(t.target,Ent) and n<20: t=t.target; n+=1   # F# rejects a cycle
    return t
def constructible(t):
    "mayHaveConstruction: isClassTy || isStructTy || isDelegateTy, NameResolution.fs:1560"
    t=strip(t)
    if t.kind=='abbrev': return t.target in('class','struct')
    return t.kind in('class','noctor','srecord','enum')
def has_ctor(t):
    "ResolveObjectConstructorPrim: 'ctor', 'types' (an interface) or None"
    t=strip(t)
    if t.kind=='abbrev': return 'ctor' if t.target in('class','struct') else None
    return {'class':'ctor','enum':'ctor','iface':'types'}.get(t.kind)

class Env:
    TABLES=('unq','pat','mods','fqmods','acc','ar','fqacc','fqar','labels')
    pos=()
    def __init__(s):
        for k in Env.TABLES: setattr(s,k,{})
    def copy(s):
        e=Env()
        for k in Env.TABLES: setattr(e,k,dict(getattr(s,k)))
        e.pos=s.pos
        return e
ALL=False                               # AccessibleFromSomeFSharpCode
def ok(e,x):                            # IsAccessible: every place it is private to encloses where we are
    return ALL or all(e.pos[:len(a)]==a for a in x.acc)
def rok(e,x): return ok(e,x) and (ALL or x.racc is None or e.pos[:len(x.racc)]==x.racc)   # IsTyconReprAccessible

# ---- additions ------------------------------------------------------------
def add_val(e,v):                       # AddValRefToNameEnv, 1017; AddValRefsToActivePatternsNameEnv, 994
    e.unq[v.name if not v.ap else '|'+'|'.join(v.ap)+'|']=('val',v)
    for c in v.ap: e.pat[c]=('ap',v,c)
    if v.lit: e.pat[v.name]=('val',v)
def add_exn(e,x):                       # AddExceptionDeclsToNameEnv, 1612
    e.unq[x.name]=('exn',x); e.pat[x.name]=('exn',x)
def add_tycons(e,ts,root):              # AddTyconRefsToNameEnv, 1590; AddPartsOfTyconRefToNameEnv, 1547
    base=e.copy()
    for t in ts:
        if constructible(t):
            p=e.unq.get(t.name); e.unq[t.name]=('types',[t]+(p[1] if p and p[0]=='types' else []))
        if not t.rqa and t.kind=='union':
            for c in t.cases: e.unq[c]=('case',t,c); e.pat[c]=('case',t,c)
        if not t.rqa and t.kind in('record','srecord'):
            for f in t.fields: e.labels[f]=[t]+e.labels.get(f,[])
        if t.auto and t.arity==0 and t.statics:
            for n,i in t.statics.items(): e.unq[n]=('member',t,n)
    e.acc,e.ar=dict(base.acc),dict(base.ar)   # taken from the environment on entry: see 1595-1609
    e.fqacc,e.fqar=dict(base.fqacc),dict(base.fqar)
    for t in ts:
        e.acc[t.name]=[t]+e.acc.get(t.name,[]); e.ar[t.name,t.arity]=t
        if root: e.fqacc[t.name]=[t]+e.fqacc.get(t.name,[]); e.fqar[t.name,t.arity]=t
def add_modules(e,ms,root):             # AddModuleOrNamespaceRefsToNameEnv, 1643
    first={}
    for m in ms: first.setdefault(m.name,m)
    for n,m in first.items():
        if not ok(e,m): continue
        e.mods[n]=[m]+e.mods.get(n,[])
        if root: e.fqmods[n]=[m]+e.fqmods.get(n,[])
    for m in ms:
        if m.auto and m.kind=='module': add_contents(e,m,False)
def add_contents(e,m,root):             # AddModuleOrNamespaceContentsToNameEnv, 1675
    for x in m.ents:
        if x.kind=='exn' and ok(e,x): add_exn(e,x)
    ts=[x for x in m.ents if not x.container and ok(e,x)]
    if ts: add_tycons(e,ts,False)
    for v in m.vals:
        if ok(e,v): add_val(e,v)
    add_modules(e,[x for x in m.ents if x.container],root)
def add_abbrev(e,name,ms):              # AddModuleAbbrevToNameEnv, 1626
    e.mods[name]=list(ms)+e.mods.get(name,[])
def add_root(e,root):                   # AddLocalRootModuleOrNamespace, CheckDeclarations.fs:350
    add_modules(e,[x for x in root.ents if x.container],True)
    ts=[x for x in root.ents if not x.container]
    if ts: add_tycons(e,ts,True)
def sub(m,n):                           # ModulesAndNamespacesByDemangledName: the first of a name
    for x in m.ents:
        if x.container and x.name==n: return x
def find_modules(e,path,fq=False):      # ResolveLongIdentAsModuleOrNamespace, 2894: every one, newest first
    out=[]
    for m in (e.fqmods if fq else e.mods).get(path[0],[]):
        if not ok(e,m): continue
        for n in path[1:]:
            m=sub(m,n)
            if m is not None and not ok(e,m): m=None
            if m is None: break
        if m is not None: out.append(m)
    return out
def do_open(e,path,fq=False):           # TcOpenModuleOrNamespaceDecl; AddModuleOrNamespaceRefsContentsToNameEnv, 1715
    ms=find_modules(e,path,fq)
    for m in reversed(ms): add_contents(e,m,False)
    return ms
def open_type(e,t):                     # AddStaticContentOfTypeToNameEnv, 1371
    t=strip(t)
    if t.kind=='union' and not t.rqa:
        for c in t.cases: e.unq[c]=('case',t,c); e.pat[c]=('case',t,c)
    if t.kind in('record','srecord') and not t.rqa:
        for f in t.fields: e.labels[f]=[t]+e.labels.get(f,[])
    if t.kind=='enum':
        for c in t.cases: e.unq[c]=('member',t,c)
    for n in t.statics: e.unq[n]=('member',t,n)

# ---- readers: each returns None or (item, how many names it used, entities on the way)
by_arity=lambda ts: sorted(dedupe(ts),key=lambda t:t.arity)      # CheckForTypeLegitimacyAndMultiple..., 2835
def dedupe(ts):
    out=[]
    for t in ts:
        if not any(t is o for o in out): out.append(t)
    return out
def types_in(m,n):                                   # LookupTypeNameInEntityNoArity, 1246: newest first
    return [x for x in reversed(m.ents) if not x.container and x.name==n]
def type_in_arity(m,n,a):                            # LookupTypeNameInEntityHaveArity, 1210: the first of a name
    for x in m.ents:
        if not x.container and x.name==n and x.arity==a: return x
    for x in m.ents:
        if not x.container and x.name==n and x.arity==0: return x
def case_in(m,n):                                    # TryFindTypeWithUnionCase, 80: the first
    for x in m.ents:
        if x.kind=='union' and n in x.cases: return x

def in_type(t,path,used,ents,mode):                  # ResolveLongIdentInTypePrim, 3109
    n=path[0]; ents=ents+[(used-1,t)]; s=strip(t)
    if s.kind=='union' and n in s.cases: return (('case',s,n),used+1,ents)
    if s.kind=='enum' and n in s.cases: return (('member',s,n),used+1,ents)
    if s.kind in('record','srecord') and n in s.fields: return (('member',s,n),used+1,ents)
    if mode=='expr' and n in s.statics: return (('member',s,n),used+1,ents)
    return None
def in_types(ts,path,used,ents,mode):
    for t in ts:
        r=in_type(t,path,used,ents,mode)
        if r: return r
def ctor_of(ts,used,ents):
    for t in ts:
        c=has_ctor(t)
        if c: return ((c,t),used,ents)
def expr_in_module(e,m,path,used,ents):                # ResolveExprLongIdentInModuleOrNamespace, 3372
    n,rest=path[0],path[1:]; ents=ents+[(used-1,m)]
    for v in m.vals:
        if (v.name if not v.ap else None)==n and ok(e,v): return (('val',v),used+1,ents)
    for x in m.ents:
        if x.kind=='exn' and x.name==n and ok(e,x): return (('exn',x),used+1,ents)
    u=case_in(m,n)
    if u and not rok(e,u): u=None
    if u and not u.rqa: return (('case',u,n),used+1,ents)
    ts=by_arity([t for t in types_in(m,n) if ok(e,t)])
    r=in_types(ts,rest,used+1,ents,'expr') if rest else ctor_of(ts,used+1,ents)
    if r: return r
    if rest:
        s=sub(m,n)
        if s and ok(e,s):
            r=expr_in_module(e,s,rest,used+1,ents)
            if r: return r
    if u: return (('case',u,n),used+1,ents)
def expr(e,path,fq=False):                           # ResolveExprLongIdentPrim, 3509
    if path[0]=='global': path=path[1:]; return expr(e,path,len(path)>1)
    n,rest=path[0],path[1:]
    if not rest and not fq:
        i=e.unq.get(n)
        if i and i[0]!='types': return (i,1,[])
        if i:
            r=ctor_of(by_arity(i[1]),1,[])
            if r: return r
        r=ctor_of(by_arity(e.acc.get(n,[])),1,[])
        if r: return r
        ts=by_arity(e.acc.get(n,[]))
        if i: return None                            # typeError is raised, 3582
        return (('bare',ts[0]),1,[]) if ts else None
    i=None if fq else e.unq.get(n)
    if i and i[0]=='val': return (i,1,[])
    for m in (e.fqmods if fq else e.mods).get(n,[]):
        if not ok(e,m): continue
        r=expr_in_module(e,m,rest,1,[])
        if r: return r
    r=in_types(by_arity((e.fqacc if fq else e.acc).get(n,[])),rest,1,[],'expr')
    if r: return r
    if i and i[0]!='types': return (i,1,[])
def pat_in_module(e,m,path,used,ents):                 # ResolvePatternLongIdentInModuleOrNamespace, 3726
    n,rest=path[0],path[1:]; ents=ents+[(used-1,m)]
    u=case_in(m,n)
    if u and rok(e,u): return (('case',u,n),used+1,ents)
    for x in m.ents:
        if x.kind=='exn' and x.name==n and ok(e,x): return (('exn',x),used+1,ents)
    hit=None
    for v in m.vals:
        if n in v.ap: hit=v                          # Seq.fold add, NameResolution.fs:142: the last
    if hit and ok(e,hit): return (('ap',hit,n),used+1,ents)
    for v in m.vals:
        if not v.ap and v.name==n and ok(e,v): return (('val',v),used+1,ents)
    ts=[t for t in types_in(m,n) if ok(e,t)]
    r=in_types(ts,rest,used+1,ents,'pat') if rest else ctor_of(ts,used+1,ents)
    if r: return r
    if rest:
        s=sub(m,n)
        if s and ok(e,s): return pat_in_module(e,s,rest,used+1,ents)
def pattern(e,path,fq=False):                        # ResolvePatternLongIdentPrim, 3808
    if path[0]=='global': return pattern(e,path[1:],True)
    n,rest=path[0],path[1:]
    if not rest and not fq:
        i=e.pat.get(n)
        return (i,1,[]) if i else (('newdef',),1,[])
    if rest:
        r=in_types((e.fqacc if fq else e.acc).get(n,[]),rest,1,[],'pat')
        if r: return r
        for m in (e.fqmods if fq else e.mods).get(n,[]):
            if not ok(e,m): continue
            r=pat_in_module(e,m,rest,1,[])
            if r: return r
def type_in_module(e,m,path,arity,used,ents):          # ResolveTypeLongIdentInModuleOrNamespace, 3988: every one
    n,rest=path[0],path[1:]; ents=ents+[(used-1,m)]
    if not rest:
        if arity is None: return [(('type',t),used+1,ents) for t in types_in(m,n) if ok(e,t)]
        t=type_in_arity(m,n,arity)
        return [(('type',t),used+1,ents)] if t and ok(e,t) else []
    s=sub(m,n)                                       # nothing is nested in an F# type
    return type_in_module(e,s,rest,arity,used+1,ents) if s and ok(e,s) else []
def type_name(e,path,arity=0,fq=False):              # ResolveTypeLongIdentPrim, 4027
    if path[0]=='global': return type_name(e,path[1:],arity,True)
    n,rest=path[0],path[1:]
    acc,ar=(e.fqacc,e.fqar) if fq else (e.acc,e.ar)
    if not rest:
        t=ar.get((n,arity)) or (acc.get(n) or [None])[0]
        return (('type',t),1,[]) if t else None
    out=[]
    global ALL
    for a in (arity,None):
        keep=ALL; ALL=ALL or a is None               # None: modulSearchFailed, 4075, after nothing was found
        for m in (e.fqmods if fq else e.mods).get(n,[]):
            if ok(e,m): out+=type_in_module(e,m,rest,a,1,[])
        ALL=keep
        if out: break
    out=sorted(out,key=lambda r:r[0][1].arity)
    return out[0] if out else None
def decl_of(item):
    "the id that an answer is compared by"
    k=item[0]
    if k in('val',): return item[1].id
    if k=='ap': return item[1].id
    if k=='case': return item[1].id
    if k=='member': return item[1].id
    if k in('exn','ctor','types','type','bare'): return item[1].id

def widened(f):                                       # `... +++ moduleSearch AccessibleFromSomeFSharpCode +++ tyconSearch ...`
    def g(e,path,fq=False):
        global ALL
        r=f(e,path,fq)
        if r is None and len(path)>1 and not ALL:
            ALL=True
            try: r=f(e,path,fq)
            finally: ALL=False
        return r
    return g
expr=widened(expr); pattern=widened(pattern)
