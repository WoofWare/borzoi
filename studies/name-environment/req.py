import json,sys
# build a request from a text file: "// FILE: A.fs" separators
def parse(t):
    files=[];cur=None
    for l in t.splitlines():
        if l.startswith('// FILE:'):
            cur=[l.split(':',1)[1].strip(),[]];files.append(cur)
        elif cur is not None: cur[1].append(l)
    return [{'name':n,'text':'\n'.join(x)+'\n'} for n,x in files]
if __name__=='__main__':
    print(json.dumps({'id':'x','files':parse(open(sys.argv[1]).read()),**(json.loads(sys.argv[2]) if len(sys.argv)>2 else {})}))
