import json,sys,re,collections
root=sys.argv[1]; cells=[l.rstrip('\n').split('\t') for l in open(sys.argv[2]) if l.startswith('[tfm-cell]')]
def short(long):
    m=re.match(r'\.NETCoreApp,Version=v(\d+\.\d+)',long)
    if m: return 'net'+m.group(1) if float(m.group(1))>=5 else 'netcoreapp'+m.group(1)
    m=re.match(r'\.NETStandard,Version=v(\d+\.\d+)',long)
    if m: return 'netstandard'+m.group(1)
    return None
def split(t):
    if '-' in t: b,s=t.split('-',1); return b,s
    return t,None
def fam(s): return re.match(r'[A-Za-z]*',s).group(0)
def main_pick(base,consumer,declared):
    cands=[t for t in declared if split(t)[0]==base]
    if not cands: return None
    cs=split(consumer)[1]
    for t in cands:
        if split(t)[1]==cs: return t
    cf=fam(cs) if cs else None
    same=cf is not None and any(split(t)[1] and fam(split(t)[1])==cf for t in cands)
    if not same:
        for t in cands:
            if split(t)[1] is None: return t
    return None
import os,glob
apps=sorted(glob.glob(root+'/App*/App*.fsproj'))
consumers=[]
res=collections.Counter(); examples=collections.defaultdict(list)
# map consumer label order: App0..App5 correspond to CONSUMERS order; cells list in same order
ci=0; idx=0
app_assets=[json.load(open(os.path.dirname(a)+'/obj/project.assets.json')) for a in apps]
for a in app_assets: pass
for c in cells:
    _,calias,prod,truth,ours=c
    # find app whose consumer matches: iterate in order; cells grouped by app in order
    pass
# group cells by consecutive consumer label
groups=[]; cur=None
for c in cells:
    if cur is None or cur[0]!=c[1]: cur=[c[1],[]]; groups.append(cur)
    cur[1].append(c)
assert len(groups)==len(apps),(len(groups),len(apps))
for (calias,gcells),app,assets in zip(groups,apps,app_assets):
    alias=calias.rstrip('*')
    tkey=list(assets['targets'].keys())[0]
    target=assets['targets'][tkey]
    # producers by name -> recorded framework
    rec={k.split('/')[0]:v.get('framework') for k,v in target.items() if v.get('type')=='project'}
    names=sorted(rec)
    for c in gcells:
        pass
    # match cells to producer names via declared aliases: read each producer's assets
    by_spec={}
    for n in names:
        pa=json.load(open(f'{root}/{n}/obj/project.assets.json'))
        spec=';'.join(sorted(pa['project']['frameworks'].keys()))
        by_spec.setdefault(spec,[]).append((n,pa))
    for c in gcells:
        _,_,prod,truth,ours=c
        aliases=[p.rstrip('*') for p in prod.split(';')]
        cand=by_spec.get(';'.join(sorted(aliases)))
        # pick producer whose builds' props match: ambiguous for BROWSER vs BROWSER_2 (same alias); match by effective
        n,pa=cand[0] if len(cand)==1 else (None,None)
        if n is None:
            # disambiguate by '*' markers: browser* means TPV 2.0
            want2 = 'net10.0-browser*' in prod.split(';')
            for n2,pa2 in cand:
                eff=pa2['project']['frameworks'].get('net10.0-browser',{}).get('framework')
                if (eff=='net10.0-browser2.0')==want2: n,pa=n2,pa2
        base=short(rec[n] or '')
        declared=list(pa['project']['frameworks'].keys())
        m=main_pick(base,alias,declared) if base else None
        plain = '-' not in alias and alias.lower().startswith('net') and all(('-' not in a) and a in ('net8.0','net10.0','netstandard2.0') for a in aliases) and '*' not in calias
        verdict = 'declined' if m is None else ('right' if m==truth else 'WRONG')
        res[(plain,verdict)]+=1
        if verdict=='WRONG': examples['wrong'].append((calias,prod,truth,m))
        ours_v = 'declined' if ours=='-' else ('right' if ours==truth else 'WRONG')
        res[('new',plain,ours_v)]+=1
        if m is not None and ours=='-': examples['lost'].append((calias,prod,truth,m))
for k,v in sorted(res.items(),key=str): print(v,k)
print('main wrong:',len(examples['wrong'])); [print('  ',e) for e in examples['wrong'][:40]]
print('named by main (rightly or not), declined by new:',len(examples['lost'])); [print('  ',e) for e in examples['lost']]
