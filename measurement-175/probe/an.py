import json,sys,collections
o=json.load(open(sys.argv[1])); _,lib,src,dll=o
f=lambda r:(r['File'].rsplit('/',1)[-1],r['Start']['Line'],r['Start']['Col']) if r else None
def recs(x): return [u for F in x['Files'] for u in F['Uses']]
strip=lambda us:[{k:v for k,v in u.items()} for u in us]
a,b=recs(src),recs(dll)
print('source == dll:',a==b,len(a),len(b))
for x,y in zip(a,b):
    if x!=y: print('  differs',x['SymbolName'],{k:(x[k],y[k]) for k in x if x[k]!=y[k]})
# library: symbols by declaring place
defs=collections.defaultdict(set)
for u in recs(lib):
    if u['DeclRange'] and u['IsFromDefinition']: defs[f(u['DeclRange'])].add((u['SymbolKind'],u['LogicalName'] or u['SymbolName'],u['XmlDocSig'],u['IsConstructor']))
seen=set()
print('| use | kind | name | decl place | defs there in the library | XmlDocSig |')
for u in a:
    if u['Assembly']!='Lib': continue
    d=f(u['DeclRange']); k=(u['SymbolName'],u['SymbolKind'],d,u['XmlDocSig'],u['IsConstructor'])
    if k in seen or u['SymbolKind']=='namespace': continue
    seen.add(k)
    D=defs.get(d,set())
    print('|',u['Range']['Start']['Line'],'|',u['SymbolKind'],'ctor' if u['IsConstructor'] else '','|',u['SymbolName'],'/',u['LogicalName'],'|',d,'|',[(x[0],x[1],x[3]) for x in D],'|',u['XmlDocSig'],u['FullName'],'arity',u['GenericArity'],'|')
print('places in the library declaring more than one symbol:')
for d,D in sorted(defs.items()):
    if len(D)>1: print('  ',d,sorted((str(x[0]),str(x[1]),x[3]) for x in D))
