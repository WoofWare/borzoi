"""try.py FILE...: grade hand-written programs. In each, `-- name.fs` starts a
file; a line that ends in `//?` is a probe: names on it are compared, and an
error of F#'s on it is allowed. Lines `refs: a.dll b.dll` before the first
file add references."""
import json,re,sys
from pathlib import Path
KW=set("let in match with type module namespace open and rec private member static of fun function if then else do new class end interface exception mutable inline internal public global as when true false abstract val struct int string unit not".split())
for path in sys.argv[1:]:
    files=[];refs=[]
    for l in Path(path).read_text().split('\n'):
        if l.startswith('-- '): files.append((l[3:].strip(),[]))
        elif not files:
            if l.startswith('refs:'): refs=l[5:].split()
        else: files[-1][1].append(l)
    probes=[(n,i) for n,ls in files for i,l in enumerate(ls,1) if l.rstrip().endswith('//?')]
    names=sorted(set(w for _,ls in files for l in ls for w in re.findall(r"[A-Za-z_][\w']*",l.split('//')[0]))-KW)
    print(json.dumps(dict(id=Path(path).stem,files=[dict(name=n,text='\n'.join(ls)) for n,ls in files],refs=refs,probes=probes,opens=[],strict=[],names=names,sample=6)))
