import collections, sys
def text(path):
    b=open(path,'rb').read()
    return b[3:] if b.startswith(b'\xef\xbb\xbf') else b
ROOT='/tmp/claude-0/s/074621333930/scratchpad/corpus/project-corpus/'
def site(s):
    if s=='-' or s.startswith('outside:'): return None
    p,a,b=s.rsplit(':',2); return (p,int(a),int(b))
recs=[]
for line in open('corpus.tsv'):
    f=line.rstrip('\n').split('\t')
    if not f[0].startswith(ROOT): continue
    at,name,kind,cls,fromdef,ctor,cg,decl,sig,imp,doc,full=f
    recs.append(dict(at=site(at),name=name,kind=kind,cls=cls,fromdef=fromdef=='true',ctor=ctor=='true',cg=cg=='true',decl=site(decl),sig=site(sig),imp=site(imp),doc=doc,full=full))
print('records',len(recs))
fsi=lambda s: s[0].lower().endswith('.fsi')
short=lambda s: f"{s[0][len(ROOT):]}:{s[1]}-{s[2]}"
# declaring records: at == decl
decls={}
for r in recs:
    if r['decl'] and r['at']==r['decl']:
        decls.setdefault((r['at'],r['cls'],r['ctor']),r)
# Q1a: declarations in signature files with no link
nolink=collections.Counter(); link=collections.Counter(); examples=collections.defaultdict(list)
for (at,cls,ctor),r in decls.items():
    if not fsi(at): continue
    k=('ctor' if ctor else cls)+(' cg' if r['cg'] else '')
    linked = r['imp'] is not None and r['imp']!=at and not fsi(r['imp'])
    (link if linked else nolink)[k]+=1
    if not linked and len(examples[k])<3: examples[k].append(short(at)+' '+r['name'])
print('\nQ1a sig-file declarations: linked / not linked, by F# symbol class')
for k in sorted(set(link)|set(nolink)): print(f'  {k:28} linked={link[k]:5} no link={nolink[k]:5}  e.g. {examples[k]}')
# F# pairs (sig site, impl site)
fs_pairs=set(); kinds_of_pair=collections.defaultdict(set)
for r in recs:
    a,s_,i=r['at'],r['sig'],r['imp']
    if not r['decl'] or r['at']!=r['decl']: continue
    k='ctor' if r['ctor'] else r['cls']
    if fsi(a) and i and i!=a and not fsi(i): fs_pairs.add((a,i)); kinds_of_pair[(a,i)].add(k)
    if not fsi(a) and s_ and s_!=a and fsi(s_): fs_pairs.add((s_,a)); kinds_of_pair[(s_,a)].add(k)
# our pairs
our_pairs=set(); our_class={}
groups=[]
for line in open('corpus-groups.tsv'):
    sites,cls,status,places,sigp=line.rstrip('\n').split('\t')
    ss=[site(x) for x in sites.split(';')]
    if not ss[0][0].startswith(ROOT): continue
    groups.append(dict(sites=ss,cls=cls,status=status,places=int(places),sigp=int(sigp)))
    for a in ss:
        for b in ss:
            if fsi(a) and not fsi(b): our_pairs.add((a,b)); our_class[(a,b)]=cls
print('\nQ1b pairs: F#',len(fs_pairs),'ours',len(our_pairs),'both',len(fs_pairs&our_pairs))
ours_only=our_pairs-fs_pairs; fs_only=fs_pairs-our_pairs
print(' ours, not F#:',len(ours_only), collections.Counter(our_class[p] for p in ours_only))
for p in sorted(ours_only)[:8]: print('   ',short(p[0]),'->',short(p[1]),our_class[p])
print(' F#, not ours:',len(fs_only), collections.Counter('/'.join(sorted(kinds_of_pair[p])) for p in fs_only).most_common(12))
for p in sorted(fs_only)[:12]: print('   ',short(p[0]),'->',short(p[1]),kinds_of_pair[p])
# Q2 strict sites
by_decl=collections.defaultdict(list)
for r in recs:
    if r['decl']: by_decl[r['decl']].append(r)
ONE={'member','type','unioncase','field','genericparameter'}
def strict(s):
    rs=by_decl.get(s,[])
    ks={r['kind'] for r in rs}
    return len(ks)==1 and ks<=ONE and not any(r['ctor'] or r['cg'] for r in rs)
graded=[g for g in groups if not g['status'].startswith('ungraded')]
stay=[g for g in graded if all(strict(s) for s in g['sites'])]
c=collections.Counter
print('\nQ2 graded',len(graded),'stay',len(stay))
print(' graded by outcome', c(g['status'] for g in graded)); print(' stay by outcome', c(g['status'] for g in stay))
print(' places',sum(g['places'] for g in graded),'->',sum(g['places'] for g in stay),' sig places',sum(g['sigp'] for g in graded),'->',sum(g['sigp'] for g in stay))
print(' graded by class',c(g['cls'] for g in graded)); print(' stay by class',c(g['cls'] for g in stay))
gone=[g for g in graded if g not in stay]
why=c()
for g in gone:
    for s in g['sites']:
        rs=by_decl.get(s,[])
        if not strict(s):
            ks=sorted({('ctor' if r['ctor'] else 'cg' if r['cg'] else r['kind'] or 'nokind') for r in rs}); why['+'.join(ks)]+=1; break
print(' dropped, by kinds at the site:',why.most_common(15))
# 2225
for g in groups:
    if any(s[0].endswith('LinkedTrie.fs') and 'LinkedTrieBuilder' in text(s[0])[s[1]:s[2]].decode() for s in g['sites']): print('\nLinkedTrieBuilder:',g['cls'],g['status'],[short(s) for s in g['sites']], [ (r['kind'],r['ctor'],short(r['at'])) for s in g['sites'] for r in by_decl.get(s,[])][:8])
print('\n--- F#-only pairs, by what our groups say of each side')
site_group={}
for g in groups:
    for s in g['sites']: site_group.setdefault(s,[]).append(g)
cnt=collections.Counter(); ex=collections.defaultdict(list)
for p in fs_only:
    a=site_group.get(p[0],[]); b=site_group.get(p[1],[])
    ka='/'.join(sorted({g['cls']+':'+g['status'].split(':')[0]+(':'+g['status'].split(':',1)[1] if g['status'].startswith('ungraded') else '') for g in a})) or 'no group'
    kb='/'.join(sorted({g['cls']+':'+g['status'].split(':')[0]+(':'+g['status'].split(':',1)[1] if g['status'].startswith('ungraded') else '') for g in b})) or 'no group'
    k=ka+'  ||  '+kb; cnt[k]+=1
    if len(ex[k])<2: ex[k].append(short(p[0])+' -> '+short(p[1]))
for k,n in cnt.most_common(): print(n,k,ex[k])
print('\n--- union-case testers (IsX) and what they point at')
for r in recs:
    if r['name'].startswith('Is') and r['decl'] and r['at']!=r['decl'] and r['kind']=='member':
        tgt=site_group.get(r['decl'],[])
        if any(g['cls']=='union case' for g in tgt):
            print(' ',short(r['at']),r['name'],'->',[ (g['cls'],g['status']) for g in tgt])
print('\n--- parameters F# links, renamed or not')
ren=0; same=0; rex=[]
for r in recs:
    if r['cls']=='Mfv' and r['at']==r['decl'] and not fsi(r['at']) and r['sig'] and fsi(r['sig']) and r['sig']!=r['at']:
        sname=text(r['sig'][0])[r['sig'][1]:r['sig'][2]].decode()
        if any(g['cls']=='other kind' for g in site_group.get(r['sig'],[])):
            if sname==r['name']: same+=1
            else: ren+=1; rex.append(f"{short(r['sig'])} {sname} -> {short(r['at'])} {r['name']}")
print(' same name',same,'renamed',ren, rex[:5])
print('\n--- graded symbols the stricter rule drops')
for g in gone:
    s=g['sites'][0]
    print(' ',g['cls'],g['status'],short(s),text(s[0])[s[1]:s[2]].decode(), sorted({('ctor' if r['ctor'] else r['kind']) for x in g['sites'] for r in by_decl.get(x,[])}), 'places',g['places'])
