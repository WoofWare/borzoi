from issues_check import *
import issues_check
CASES={
 '2206 a module that holds a generic type without the next name':[N('L.fs','Min.Generic',mod('Parser',t('class','State',arity=1,statics=['Empty']))),M('P.fs','Use',op('Min.Generic'),t('union','Stage',cases=['Parser','Lexer']),E('Parser.State.Length'),E('Parser.State.Empty'),E('Parser.State'))],
 '2108 a namespace implied by a longer header':[N('S.fs','Sys',t('class','DateTime',statics=['UtcNow'])),M('D.fs','Acme.DateTime.UtcNow',t('class','Year',statics=['Foo'])),N('U.fs','Acme',op('Sys'),mod('Use',E('DateTime.UtcNow.Year.Foo'),E('DateTime.UtcNow')))],
 '1355 the root\'s path against the enclosing namespace\'s':[N('A.fs','Outer.G.Demo',mod('Calc',val('Zero'))),N('B.fs','G.Demo',mod('Calc',val('Zero'))),N('U.fs','Outer',mod('M',E('G.Demo.Calc.Zero'),E('global.G.Demo.Calc.Zero')))],
 '1336 a module beside a type of its name':[N('L.fs','Lib',mod('A',t('class','B'),mod('B',val('v')))),M('P.fs','P',E('Lib.A.B.v'),E('Lib.A.B'),TY('Lib.A.B'))],
 '473 and 1339 a case by its module':[M('L.fs','Lib',t('union','UV',cases=['X','W']),mod('M',t('union','U',cases=['UC']))),M('P.fs','P',PT('Lib.W'),E('Lib.W'),E('Lib.M.UC'),PT('Lib.M.UC'))],
 '1358 a single name after global':[N('L.fs','',t('class','Rooty')),N('O.fs','Outer',t('class','Rooty')),M('P.fs','P',op('Outer'),TY('global.Rooty'),E('global.Rooty'),TY('Rooty'))],
 '1425 a namespace that lacks the next name':[N('L.fs','Demo',t('class','Other')),M('P.fs','P',t('class','Demo',statics=['Zero']),E('Demo.Zero'),E('Demo.Other'))],
 '2191 a capital bound by a pattern, in an AutoOpen module':[N('S.fs','Sys',t('class','Random')),N('C.fs','App',mod('Config',val('Random'),auto=True)),M('P.fs','P',op('Sys'),op('App'),E('Random'))],
 '2235 an active pattern in the module, then a constructor':[N('S.fs','Sys',t('class','Uri')),M('P.fs','P',ap('Even','Odd'),op('Sys'),E('Uri'))],
}
o=Oracle(); bad=0
for k,fs in CASES.items():
    for f in fs: f.write()
    evaluate(fs); out,rej=compare(fs,o.ask(fs)); print('##',k)
    if out is None: print('  rejected',rej[0]['M']); continue
    for d,v,ours,got in out:
        print('  ',d.mode,'.'.join(d.path),'| model',(ours[0],decl_of(ours)) if ours else None,'| F#',sorted((g[1],g[2],g[0]) for g in got),v); bad+=v.startswith('WRONG')
print('disagreements',bad)
