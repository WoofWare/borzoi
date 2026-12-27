import json,sys,re
a=json.load(open('<tmp>'))
d={i['number']:i for i in a}
lim=int(sys.argv[1])
for n in map(int,sys.argv[2:]):
    i=d[n]; b=(i['body'] or '')
    b=re.sub(r'🤖 Generated with.*','',b).strip()
    b=re.sub(r'\n\s*\n+','\n',b)
    print(f"##### {n} [{i['state']}] {i['title']}\n{b[:lim]}{'…' if len(b)>lim else ''}\n")
