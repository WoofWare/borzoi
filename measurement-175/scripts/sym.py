import sys,csv,collections
def load(tsvs):
    R=[]
    for t in tsvs: R+=list(csv.DictReader(open(t),delimiter='\t',quoting=csv.QUOTE_NONE))
    return R
names,*tsvs=sys.argv[1:]
R=[r for r in load(tsvs) if r['ctor']=='false']
un=collections.Counter(); S=[]
for l in open(names):
    f=l.rstrip('\n').split('\t')
    if f[0]=='U': un[f[2]]+=int(f[3])
    else: S.append(f)
print('uses',len(R)); print(collections.Counter(r['ours'].split(':')[0] for r in R))
def kind(r): return r['kind']+('/'+r['vkind'] if r['vkind'] else '')
by=collections.defaultdict(list)
for r in R:
    if r['decl']!='-' and r['kind']!='namespace': by[(kind(r),r['decl'],r['name'])].append(r)
T=collections.defaultdict(collections.Counter)
tail=lambda t:t.split('.')[-1].strip().strip('`')
bad=[]
ok={'same-place','case'}
for (k,d,n),rs in by.items():
    found=all(r['ours'].split(':')[0] in ok for r in rs)
    miss=[r for r in rs if r['ours'].split(':')[0] not in ok]
    flagged=un[n.strip('`')]>0
    T[k]['symbols']+=1; T[k]['uses']+=len(rs)
    if found: T[k]['all found, provable' if not flagged else 'all found, but the name is open elsewhere']+=1
    else:
        noplace=all(r['ours'].startswith('no-place') for r in miss)
        if flagged: T[k]['some missed, name says so']+=1
        elif noplace: T[k]['found, no place for the key']+=1
        else: T[k]['some missed, NOTHING says so']+=1; bad.append((k,n,collections.Counter((r['ours'].split(':')[0],tail(r['text'])) for r in miss).most_common(3)))
cols=['symbols','uses','all found, provable','all found, but the name is open elsewhere','some missed, name says so','found, no place for the key','some missed, NOTHING says so']
print('| kind | '+' | '.join(cols)+' |')
tot=collections.Counter()
for k in sorted(T): print('|',k,'|',' | '.join(str(T[k][c]) for c in cols),'|'); tot.update(T[k])
print('| all |',' | '.join(str(tot[c]) for c in cols),'|')
print('bad',len(bad),bad[:15])
# public surface with no cross-project use
used={d for (_,d,_) in by}
sc=collections.defaultdict(collections.Counter)
for s in S:
    if s[1]=='Case' or s[4]=='-' or s[3]!='Public' or 'ctor' in s[1]: continue
    if s[4] in used: continue
    sc[s[1]]['unused, name appears nowhere open' if un[s[2]]==0 else 'unused, name open somewhere']+=1
print('surface not used outside:',{k:dict(v) for k,v in sc.items()})
