"""The same semantics as a log: nothing is copied into tables. Each reader asks the contributors newest first,
by name, and stops as soon as the answer is settled. A contributor or container may be marked as holding things
that are not known; a reader that comes to such a mark raises Decline. The readers have no other guard."""
import model
from model import Ent, Val, strip, constructible, has_ctor
class Decline(Exception): pass
UNK=object()

# what one container puts in each table for one name, newest first (AddModuleOrNamespaceContentsToNameEnv read backwards)
def own(m,table,n):
    if m.hidden: yield UNK
def nested_auto(m): return [x for x in m.ents if x.kind=='module' and x.auto]
def t_unq(t,n):      # one type's effect on the unqualified table, newest first
    if t.auto and t.arity==0 and n in t.statics: yield ('member',t,n)
    if t.kind=='union' and not t.rqa and n in t.cases: yield ('case',t,n)
    if t.name==n and constructible(t): yield ('type',t)
def t_pat(t,n):
    if t.kind=='union' and not t.rqa and n in t.cases: yield ('case',t,n)
def contents(m,table,n,seen=()):
    if m.hidden: yield UNK                      # where in the container it stands is not known: so before the rest
    if table in('mods',):
        for x in reversed(nested_auto(m)): yield from contents(x,table,n)
        for x in m.ents:
            if x.container and x.name==n: yield x; break
        return
    for x in reversed(nested_auto(m)): yield from contents(x,table,n)
    if table=='unq':
        for v in reversed(m.vals):
            if (v.name if not v.ap else None)==n: yield ('val',v)
        for t in reversed(m.ents):
            if not t.container: yield from t_unq(t,n)
        for x in reversed(m.ents):
            if x.kind=='exn' and x.name==n: yield ('exn',x)
    elif table=='pat':
        for v in reversed(m.vals):
            if v.lit and v.name==n: yield ('val',v)
            elif n in v.ap: yield ('ap',v,n)
        for t in reversed(m.ents):
            if not t.container: yield from t_pat(t,n)
        for x in reversed(m.ents):
            if x.kind=='exn' and x.name==n: yield ('exn',x)
    elif table=='acc':
        for t in reversed(m.ents):
            if not t.container and t.name==n: yield t

class Log:
    __slots__=('e','parent')
    def __init__(s,parent=None,e=None): s.e=e; s.parent=parent
    def add(s,*e): return Log(s,e)
    def scan(s,table,n,fq=False):
        l=s
        while l is not None and l.e is not None:
            k=l.e[0]; a=l.e[1]
            root=k in('rmods','rtypes')
            if k=='unknown': yield UNK
            elif k in('mods','rmods'):          # AddModuleOrNamespaceRefsToNameEnv
                ms=a
                if table=='mods' and fq:
                    if root:
                        for m in ms:
                            if m.name==n: yield m; break
                else:
                    if not fq:
                        for m in reversed(ms):
                            if m.auto and m.kind=='module': yield from contents(m,table,n)
                    if table=='mods':
                        for m in ms:
                            if m.name==n: yield m; break
            elif k in('types','rtypes'):
                if fq and not root: pass
                elif table=='acc':
                    for t in reversed(a):
                        if t.name==n: yield t
                elif table in('unq','pat') and not fq:
                    for t in reversed(a): yield from (t_unq if table=='unq' else t_pat)(t,n)
            elif fq: pass
            elif k=='contents': yield from contents(a,table,n)
            elif k=='val':
                if table=='unq' and not a.ap and a.name==n: yield ('val',a)
                if table=='pat':
                    if a.lit and a.name==n: yield ('val',a)
                    elif n in a.ap: yield ('ap',a,n)
            elif k=='exn':
                if table in('unq','pat') and a.name==n: yield ('exn',a)
            elif k=='alias':
                if table=='mods' and n==l.e[2]: yield from a
            elif k=='opentype':
                t=a
                if t.hidden: yield UNK
                if table=='unq':
                    if n in t.statics: yield ('member',t,n)
                    elif t.kind=='enum' and n in t.cases: yield ('member',t,n)
                    elif t.kind=='union' and not t.rqa and n in t.cases: yield ('case',t,n)
                if table=='pat' and t.kind=='union' and not t.rqa and n in t.cases: yield ('case',t,n)
            l=l.parent

def known(g):
    for x in g:
        if x is UNK: raise Decline
        yield x
def first(g):
    for x in known(g): return x
def fewest(g):
    "stable sort by type parameters, newest first, reading no further than a type with none"
    got=[]
    for t in known(g):
        if not any(t is o for o in got): got.append(t)
        if t.arity==0: break
    # one with none is first whatever is older; the rest still come, in case it lacks what is asked for
    return got
def by_arity(g):
    "lazily: the types without parameters newest first, then the others by their number. Everything older is read only if asked for"
    held=[]; seen=[]
    for t in known(g):
        if any(t is o for o in seen): continue
        seen.append(t)
        if t.arity==0: yield t
        else: held.append(t)
    yield from sorted(held,key=lambda t:t.arity)
# container reads: absence is only known of a container that hides nothing
def miss(m):
    if m.hidden: raise Decline
def val_in(m,n):
    for v in m.vals:
        if not v.ap and v.name==n: return v
    miss(m)
def ap_in(m,n):
    h=None
    for v in m.vals:
        if n in v.ap: h=v
    miss(m)                                     # a later pattern may have the case too
    return h
def exn_in(m,n):
    for x in m.ents:
        if x.kind=='exn' and x.name==n: return x
    miss(m)
def case_in(m,n):
    if m.hidden: raise Decline                  # another union before it could have the case
    for x in m.ents:
        if x.container: continue
        if x.hidden: raise Decline              # so could one whose cases are not all known
        if x.kind=='union' and n in x.cases: return x
def types_in(m,n):
    if m.hidden: raise Decline
    yield from model.types_in(m,n)
def sub(m,n):
    r=model.sub(m,n)
    if r is None: miss(m)
    return r
def in_type(t,path,used,ents,mode):
    if strip(t).hidden: raise Decline
    return model.in_type(t,path,used,ents,mode)
def in_types(ts,*a):
    for t in ts:
        r=in_type(t,*a)
        if r: return r
def ctor_of(ts,used,ents):
    for t in ts:
        if strip(t).hidden: raise Decline
        c=has_ctor(t)
        if c: return ((c,t),used,ents)
def expr_in_module(m,path,used,ents):
    n,rest=path[0],path[1:]; ents=ents+[(used-1,m)]
    v=val_in(m,n)
    if v: return (('val',v),used+1,ents)
    x=exn_in(m,n)
    if x: return (('exn',x),used+1,ents)
    u=case_in(m,n)
    if u and not u.rqa: return (('case',u,n),used+1,ents)
    ts=by_arity(types_in(m,n))
    r=in_types(ts,rest,used+1,ents,'expr') if rest else ctor_of(ts,used+1,ents)
    if r: return r
    if rest:
        s=sub(m,n)
        if s:
            r=expr_in_module(s,rest,used+1,ents)
            if r: return r
    if u: return (('case',u,n),used+1,ents)
def expr(e,path,fq=False):
    if path[0]=='global': path=path[1:]; return expr(e,path,len(path)>1)
    n,rest=path[0],path[1:]
    i=None if fq else first(e.scan('unq',n))
    if not rest and not fq:
        if i and i[0]!='type': return (i,1,[])
        if i:
            def run():                          # the types that stand at the top of the slot, down to anything else
                for x in known(e.scan('unq',n)):
                    if x[0]!='type': return
                    yield x[1]
            r=ctor_of(by_arity(run()),1,[])
            if r: return r
        r=ctor_of(by_arity(e.scan('acc',n)),1,[])
        if r: return r
        if i: return None
        for t in by_arity(e.scan('acc',n)): return (('bare',t),1,[])
        return None
    if i and i[0]=='val': return (i,1,[])
    for m in known(e.scan('mods',n,fq)):
        r=expr_in_module(m,rest,1,[])
        if r: return r
    r=in_types(by_arity(e.scan('acc',n,fq)),rest,1,[],'expr')
    if r: return r
    if i and i[0]!='type': return (i,1,[])
def pat_in_module(m,path,used,ents):
    n,rest=path[0],path[1:]; ents=ents+[(used-1,m)]
    u=case_in(m,n)
    if u: return (('case',u,n),used+1,ents)
    x=exn_in(m,n)
    if x: return (('exn',x),used+1,ents)
    a=ap_in(m,n)
    if a: return (('ap',a,n),used+1,ents)
    v=val_in(m,n)
    if v: return (('val',v),used+1,ents)
    ts=types_in(m,n)
    r=in_types(ts,rest,used+1,ents,'pat') if rest else ctor_of(ts,used+1,ents)
    if r: return r
    if rest:
        s=sub(m,n)
        if s: return pat_in_module(s,rest,used+1,ents)
def pattern(e,path,fq=False):
    if path[0]=='global': return pattern(e,path[1:],True)
    n,rest=path[0],path[1:]
    if not rest and not fq:
        i=first(e.scan('pat',n))
        return (i,1,[]) if i else (('newdef',),1,[])
    if rest:
        r=in_types(known(e.scan('acc',n,fq)),rest,1,[],'pat')
        if r: return r
        for m in known(e.scan('mods',n,fq)):
            r=pat_in_module(m,rest,1,[])
            if r: return r
def type_in_module(m,path,arity,used,ents):
    n,rest=path[0],path[1:]; ents=ents+[(used-1,m)]
    if not rest:
        if m.hidden: raise Decline
        if arity is None: return [(('type',t),used+1,ents) for t in model.types_in(m,n)]
        t=model.type_in_arity(m,n,arity)
        return [(('type',t),used+1,ents)] if t else []
    if m.hidden: raise Decline                  # a type `n` could hold the rest
    s=sub(m,n)
    return type_in_module(s,rest,arity,used+1,ents) if s else []
def type_name(e,path,arity=0,fq=False):
    if path[0]=='global': return type_name(e,path[1:],arity,True)
    n,rest=path[0],path[1:]
    if not rest:
        newest=None
        for t in known(e.scan('acc',n,fq)):
            if t.arity==arity: return (('type',t),1,[])
            newest=newest or t
        return (('type',newest),1,[]) if newest else None
    for _ in known(e.scan('acc',n,fq)): pass    # a type of the head's name could hold the rest
    for a in (arity,None):
        out=[]
        for m in known(e.scan('mods',n,fq)): out+=type_in_module(m,rest,a,1,[])
        if out: return sorted(out,key=lambda r:r[0][1].arity)[0]
def find_modules(e,path,fq=False):
    """(those known, whether there may be more)"""
    out=[]; more=False
    for m in e.scan('mods',path[0],fq):
        if m is UNK: more=True; continue
        for n in path[1:]:
            s=model.sub(m,n)
            if s is None and m.hidden: more=True
            m=s
            if m is None: break
        if m is not None: out.append(m)
    return out,more
