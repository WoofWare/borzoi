"""Why the #1254 prototype loses names. Usage: lost.py DIR, where DIR/wout2/*/out.jsonl is its output, with paths that exist here."""
import glob,json,os,re,sys
from collections import Counter

S=sys.argv[1]
def regions(path):
    out=[];pos=depth=start=0
    for line in open(path,'rb').read().split(b'\n'):
        s=line.lstrip(b' \t\xef\xbb\xbf')
        if re.match(rb'#if\b',s):
            if depth==0: start=pos
            depth+=1
        elif s.startswith(b'#endif') and depth:
            depth-=1
            if depth==0: out.append((start,pos))
        pos+=len(line)+1
    return out
VER=re.compile(r'(NET|NETSTANDARD|NETCOREAPP|NETFRAMEWORK)(\d+)_(\d+)_OR_GREATER$')
def possible(w):
    vs={}
    for n,v in w.items():
        m=VER.match(n)
        if m: vs.setdefault(m[1],[]).append((int(m[2]),int(m[3]),v))
    for l in vs.values():
        l.sort()
        for a,b in zip(l,l[1:]):
            if b[2] and not a[2]: return False
    fam=[f for f in('NET','NETSTANDARD','NETFRAMEWORK') if w.get(f) or any(v for *_,v in vs.get(f,[]))]
    if len(fam)>1: return False
    if w.get('FABLE_COMPILER_PYTHON') and not w.get('FABLE_COMPILER'): return False
    return True
T=Counter(); ex=[]
for f in sorted(glob.glob(S+'/wout2/*/out.jsonl')):
    for l in open(f):
        m=json.loads(l).get('measured')
        if not m: continue
        names=m['names']; W=[{n:bool(b>>i&1) for i,n in enumerate(names)} for b in range(1<<len(names))]
        P=[i for i,w in enumerate(W) if possible(w)]
        c=Counter(); R={}
        for path,(a,z),name,g in m['lost']:
            R.setdefault(path,None)
            if R[path] is None: R[path]=regions(path)
            ins=any(x<=a<y for x,y in R[path])
            k='wrong in some world' if 'Wrong' in g else 'in #if' if ins else 'outside'
            c[k]+=1
            if all(g[i]=='Right' for i in P): c['kept if only possible worlds']+=1
            if not ins or 'Wrong' in g: ex.append((os.path.basename(os.path.dirname(f)),os.path.basename(path),name,[names[i] for i in range(len(names))],g if len(g)<5 else Counter(g),path,a))
        T.update(c); T['lost']+=len(m['lost']); T['names wrong real']+=m['real']['wrong']
        print(f"{os.path.basename(os.path.dirname(f)):60} worlds {len(W)} possible {len(P)} lost {len(m['lost'])} {dict(c)}")
print(T)
seen=Counter()
for p,f,n,names,g,path,a in ex:
    seen[(p,f)]+=1
    if seen[(p,f)]>3: continue
    b=open(path,'rb').read(); ln=b.count(b'\n',0,a)+1
    print(p.split('-')[-1],f,ln,n,names if len(names)<4 else '',dict(g) if isinstance(g,Counter) else g,'|',b.split(b'\n')[ln-1].decode(errors='replace').strip()[:110])
