import sys,re,glob,collections,csv,os
P=sys.argv[1]; names=sys.argv[2]; tsv=sys.argv[3]
W=re.compile(r"[\w']+")
deps={d:set() for d in ['WoofWare.PawPrint','WoofWare.PawPrint.App','WoofWare.PawPrint.IlDump','WoofWare.PawPrint.Test','WoofWare.PawPrint.Performance']}
for d in deps:
    for f in glob.glob(f'{P}/{d}/**/*.fs*',recursive=True):
        if '/obj/' in f or '/bin/' in f or f.endswith('proj'): continue
        deps[d]|=set(W.findall(open(f,errors='replace').read()))
used=collections.defaultdict(set)
for r in csv.DictReader(open(tsv),delimiter='\t',quoting=csv.QUOTE_NONE):
    used[r['name'].strip('`')].add(r['project'])
S=set()
for l in open(names):
    f=l.rstrip('\n').split('\t')
    if f[0]=='S' and (f[3] in('Public','Internal')) and (f[4]!='-') and 'ctor' not in f[1]: S.add((f[1].split('/')[0],f[2]))
def sp(k,n):
    s={n}
    if n.endswith('Attribute'): s.add(n[:-9])
    if k=='Case': s|={'Is'+n,'get_Is'+n}
    if n.startswith('|'): s=set(x for x in n.strip('|').split('|') if x!='_')
    return s
c=collections.Counter(); wrong=[]
for k,n in S:
    hit={d for d in deps if sp(k,n)&deps[d]}
    c[len(hit)]+=1
    for d in used.get(n,()):
        if d not in hit: wrong.append((k,n,d))
print('symbols (by name)',len(S),'number of dependents (of 5) whose text has the name:',sorted(c.items()))
print('F# use in a project the text rules out:',len(wrong),wrong[:5])
R=[r for r in csv.DictReader(open(tsv),delimiter='\t',quoting=csv.QUOTE_NONE)]
t=lambda s:s.split('.')[-1].strip().strip('`')
odd=collections.Counter((r['kind'],r['vkind'],r['ctor'],t(r['text'])[:20],r['name']) for r in R if r['kind']!='namespace' and t(r['text'])!=r['name'].strip('`'))
print('uses written another way',sum(odd.values()),odd.most_common(12))
H={(k,n) for k,n in S if any(sp(k,n)&deps[d] for d in deps)}
U={n for n in used}
print('names with a hit in some dependent',len(H),'of which F# has a use there',sum(1 for k,n in H if n in U))
