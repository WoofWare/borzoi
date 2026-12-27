"""What borzoi's main (fb138396d) answers on the same random projects, held to F#; the model's figures beside it."""
import sys,json,os,subprocess,collections,time
from project import *
from gen import Gen
class Borzoi:
    def __init__(s):
        e=os.environ; s.p=subprocess.Popen([e['W']+'/nrreplay/nrreplay',e['NR_FSCORE'],e['NR_REFPACK']+'/System.Runtime.dll'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True)
    def ask(s,files):
        s.p.stdin.write(json.dumps({'files':[{'name':f.name,'text':f.text} for f in files]})+'\n'); s.p.stdin.flush(); return json.loads(s.p.stdout.readline())
def grade(files,fc,bz):
    "[(probe, verdict, detail)]"
    ps={d.id:d for d in probes(files)}
    starts={f.name:[0]+[i+1 for i,c in enumerate(f.text) if c=='\n'] for f in files}
    import bisect
    def pos(fn,o): l=bisect.bisect_right(starts[fn],o); return l,o-starts[fn][l-1]
    fu,bu={},{}
    for u in fc['Uses']:
        if not u['Def']: fu.setdefault((u['F'],u['L']),[]).append((u['C'],u['E'],(u['DF'],u['DL']),u['K'],u['A']))
    for fn,a,b,ans in bz['rows']:
        l,c=pos(fn,a); _,e=pos(fn,b)
        if (fn,l) in ps: bu.setdefault((fn,l),[]).append((c,e,ans))
    out=[]
    for k,d in ps.items():
        any_=False; bad=None; end=d.cols[-1][1]; f=[x for x in fu.get(k,[]) if x[0]>=d.start and x[1]<=end]
        for c,e,ans in bu.get(k,[]):
            if c<d.start or e>end: continue
            any_=True
            here=[x for x in f if x[1]==e and x[0]<=c]
            fn,_,o=ans.rpartition(':')
            dec=(fn,pos(fn,int(o))[0]) if fn in starts and o.isdigit() else None
            if dec is not None and any(x[2]==dec for x in here): continue
            if dec is None and any(x[4]!='Probe' for x in here): continue
            real=[x for x in here if x[3]not in('ns',)] or [x for x in f if x[3] not in('ns','mod')]
            bad=('WRONG' if real else 'answer where F# has none',(c,e,ans),f)
        final=[x for x in f if x[3] not in('ns','mod')]
        if bad: out.append((d,)+bad)
        elif any_: out.append((d,'right',None,None))
        elif final: out.append((d,'declined',None,None))
        else: out.append((d,'nothing, as F#',None,None))
    return out
if __name__=='__main__':
    a,b=int(sys.argv[1]),int(sys.argv[2]); o=Oracle(); z=Borzoi(); c=collections.Counter(); m=collections.Counter(); per=collections.Counter(); shown=0; t=time.time()
    log=open('baseline-wrong.jsonl','w')
    for seed in range(a,b):
        fs=Gen(seed).project(); evaluate(fs); r=o.ask(fs); out,bad=compare(fs,r)
        if out is None: continue
        q=z.ask(fs); c['projects']+=1
        if 'panic' in q: c['borzoi panics']+=1; continue
        for d,v,_,_ in out: m[v if v.startswith('WRONG') else 'agree']+=d.k=='probe'
        w=0
        for d,v,x,f in grade(fs,r,q):
            c[v]+=1; c[v+' '+d.mode]+=1; w+=v=='WRONG'
            if v=='WRONG': log.write(json.dumps({'seed':seed,'at':d.id,'mode':d.mode,'path':d.path,'borzoi':x,'fsharp':f})+'\n')
        per[min(w,5)]+=1
    for k in sorted(c): print(f'{c[k]:7} {k}')
    print('model:',dict(m)); print('projects by wrong answers:',dict(sorted(per.items()))); print('%.1fs'%(time.time()-t))
