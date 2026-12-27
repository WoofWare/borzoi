"""Programs of open issues, as data: the model's answer beside F#'s. A library is written as an earlier file unless it says so."""
from project import *
import sys
t=lambda *a,**k: D('types',ts=[T(*a,**k)])
def ts(*a): return D('types',ts=list(a))
val=lambda n,*f,lit=False: D('val',name=n,lit=lit,fields=list(f))
exn=lambda n: D('exn',name=n)
ap=lambda *n: D('ap',names=list(n))
mod=lambda n,*ds,auto=False,rec=False,rqa=False: D('module',name=n,auto=auto,rqa=rqa,rec=rec,ds=list(ds))
op=lambda p: D('open',path=p.split('.'))
ot=lambda p,a=0: D('opentype',path=p.split('.'),arity=a)
al=lambda n,p: D('alias',name=n,path=p.split('.'))
_n=[0]
def pr(mode,p,a=0): _n[0]+=1; return D('probe',mode=mode,path=p.split('.'),arity=a,n=_n[0])
E=lambda p: pr('expr',p); PT=lambda p: pr('pat',p); TY=lambda p,a=0: pr('type',p,a)
def F(name,kind,path,*ds,rec=False,auto=False): return File(name,[Frag(kind,path.split('.') if path else [],list(ds),rec,auto)])
M=lambda n,p,*ds,**k: F(n,'module',p,*ds,**k)
N=lambda n,p,*ds,**k: F(n,'namespace',p,*ds,**k)
CASES={
 '2195 module abbreviation, then an open with a module of the name':[M('Lib.fs','Lib',val('map'),val('other')),N('Ns.fs','Ns',mod('List',val('map'))),
     M('Use.fs','Use',al('List','Lib'),op('Ns'),E('List.map'),E('List.other'))],
 '2145 a value, then a module of its name, in a module':[M('A.fs','A',val('X','Red'),mod('X',val('Red'))),M('P.fs','P',E('A.X.Red'))],
 '2145 an enum beside a module of its name':[M('A.fs','A',t('enum','Level',cases=['High','Low']),mod('Level',val('High'))),M('P.fs','P',E('A.Level.High'),PT('A.Level.High'))],
 '2146 the last opened module lacks the name':[M('Root.fs','Config',val('port')),N('First.fs','First',mod('Config',val('port'))),N('Second.fs','Second',mod('Config',val('host'))),
     M('P.fs','P',op('First'),op('Second'),E('Config.port'),E('Config.host'))],
 '2147 rec: exception, then a case':[M('P.fs','P',exn('Failed'),t('union','Outcome',cases=['Failed','Passed']),E('Failed'),PT('Failed'),rec=True)],
 '2147 rec: a value, then a class with a static':[M('P.fs','P',val('X','Red'),t('class','X',statics=['Red']),E('X.Red'),E('X'),rec=True)],
 '2142 a module in an AutoOpen module of an opened namespace':[N('A.fs','N',mod('Shapes',mod('Config',val('port')),auto=True)),N('B.fs','M',mod('Config',val('port'))),M('P.fs','P',op('M'),op('N'),E('Config.port'))],
 '2112 a module declared after the open':[M('R.fs','Rival.Config',val('port')),M('P.fs','P',op('Rival'),mod('Config',val('port')),E('Config.port'))],
 '1845 a module declared before the open':[N('Ns.fs','Ns',mod('Helpers',val('go'))),M('P.fs','P',mod('Helpers',val('go')),op('Ns'),E('Helpers.go'))],
 '2144 a namespace over two files, the later with `type W = X`':[N('A.fs','N',mod('A',val('X'),auto=True)),N('B.fs','N',t('abbrev','W',target='X')),M('P.fs','P',op('N'),E('X'),PT('X'))],
 '2144 second row, in a pattern':[N('A.fs','N',mod('Held',val('X'),t('abbrev','U',target='X'),auto=True),t('union','T',cases=['X','Y'])),M('P.fs','P',op('N'),PT('X'),E('X'))],
 '2143 a record X behind an abbreviation, a value X before':[N('A.fs','N',mod('T',t('record','X',fields=['F']),auto=True),t('abbrev','W',target='X')),M('P.fs','P',t('union','X',cases=['Red','Blue']),val('X','Red'),op('N'),E('X.Red'))],
 '1415 a type of a namespace\'s name':[N('E.fs','Proj',t('class','Leaf')),M('P.fs','P',t('class','Proj',statics=['Leaf']),E('Proj.Leaf'))],
 '1846 a class, then an exception of its name, by a path':[N('E.fs','O',t('class','X'),exn('X')),M('P.fs','P',op('O'),E('O.X'),E('X'))],
 '1846 the other way round':[N('E.fs','O',exn('X'),t('class','X')),M('P.fs','P',op('O'),E('O.X'),E('X'))],
 '472 an RQA case in a later fragment':[N('A.fs','N',t('union','GridE',cases=['GridC','GridF'])),N('B.fs','N',t('union','GridU',cases=['GridC','GridD'],rqa=True)),M('P.fs','P',E('N.GridC'),PT('N.GridC'))],
 '1953 a type and a module of a name, each with the case':[N('A.fs','N',t('union','A',cases=['Red','Blue']),mod('A',t('union','U',cases=['Red','Green']))),M('P.fs','P',E('N.A.Red'),PT('N.A.Red'),E('N.A.Green'))],
 '2196 a case that shares its name with a namespace':[N('A.fs','Mid',t('union','Cases',cases=['Hd','Other'])),N('B.fs','Mid.Hd',t('class','More')),M('P.fs','P',E('Mid.Hd.More'),TY('Mid.Hd.More'))],
 '2216 a type and a generic one in a later scope':[N('A.fs','A',t('class','Comparer',statics=['Default'])),N('B.fs','B',t('class','Comparer',arity=1,statics=['Default'])),M('P.fs','P',op('A'),op('B'),E('Comparer.Default'),E('Comparer'),TY('Comparer'),TY('Comparer',1))],
 '2216 a static class beside a generic one that can be made':[N('A.fs','A',t('noctor','Nul'),t('class','Nul',arity=1)),M('P.fs','P',op('A'),E('Nul'),E('A.Nul'))],
 '2153 an auto-opened value and the file\'s own module':[N('L.fs','N',mod('Auto',val('A','B'),auto=True)),M('P.fs','N.Main',mod('A',val('B')),E('A.B'))],
 '2223 row 1: a namespace inside an AutoOpen module':[M('A.fs','Prelude',mod('Acme',mod('String',val('length'))),auto=True),M('P.fs','Acme.Use',E('String.length'))],
 '2223 row 4: rec, a later module':[M('P.fs','Use',E('String.length'),mod('String',val('length')),rec=True)],
 '1939 a project module and a type of its name behind it':[N('A.fs','Core',t('class','Map',arity=2)),N('B.fs','Lib',mod('Map',val('mine'))),M('P.fs','P',op('Core'),op('Lib'),TY('Map',2),E('Map.mine'))],
 '2101 a class in the file\'s own namespace, a value open everywhere':[M('L.fs','Everywhere',val('Hd'),auto=True),N('A.fs','App',t('class','Hd')),N('U.fs','App',mod('Use',E('Hd')))],
 '1996 a type declared after an open that brings a module':[N('L.fs','S',mod('DirectOps',val('directValue'))),M('P.fs','P',op('S'),t('class','DirectOps',statics=['directValue']),E('DirectOps.directValue'))],
}
def model_name(i): return i[2] if len(i)>2 else getattr(i[1],'name','')
if __name__=='__main__':
    o=Oracle(); bad=0
    for k,fs in CASES.items():
        for f in fs: f.write()
        evaluate(fs); r=o.ask(fs); out,rej=compare(fs,r)
        print('##',k)
        if out is None: print('   F# rejects a declaration:',[(e['F'],e['L'],e['Code'],e['M'][:90]) for e in rej]); continue
        for d,v,ours,got in out:
            a=ours[0:] if isinstance(ours,tuple) else ours
            show=lambda i: 'nothing' if i is None else i if isinstance(i,str) else f"{i[0]} {model_name(i)}@{'%s:%d'%decl_of(i) if decl_of(i) else 'built in'}"
            print(f"   {d.mode:4} {'.'.join(d.path):22} model: {show(a):40} F#: {', '.join(sorted(f'{g[1]} {g[2]}@{g[0][0]}:{g[0][1]}' for g in got)) or 'nothing'}   {'agree' if v.startswith('ok') else v}")
            bad+=not v.startswith('ok')
    print('disagreements:',bad)
