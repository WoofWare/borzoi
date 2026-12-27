from issues_check import *
import issues_check
CASES={
 '2196 one file, merged':[File('A.fs',[Frag('namespace',['Mid'],[t('union','Cases',cases=['Hd','Other'])]),Frag('namespace',['Mid','Hd'],[t('class','More')])]),M('P.fs','P',E('Mid.Hd.More'),TY('Mid.Hd.More'),PT('Mid.Hd'))],
 'two root files, one opening the other\'s name by a global block':[File('A.fs',[Frag('namespace',[],[mod('X',val('Y'))]),Frag('namespace',['N'],[mod('U',E('X.Y'))])]),M('P.fs','P',E('X.Y'))],
 'opens of a global block reach the next block of the file':[N('A.fs','Q',mod('X',val('Y'))),File('B.fs',[Frag('namespace',[],[op('Q'),t('class','Z')]),Frag('namespace',['N'],[mod('U',E('X.Y'),E('Z'))])]),M('P.fs','P',E('X.Y'))],
 'a type between a value and another type of the name':[M('P.fs','P',t('class','X',arity=1),val('X'),t('class','X'),E('X'))],
 'a value hides older types of its name for good':[M('P.fs','P',t('class','X'),val('X'),t('noctor','X',arity=1),E('X'),TY('X'))],
}
issues_check.CASES=CASES
o=Oracle()
for k,fs in CASES.items():
    for f in fs: f.write()
    evaluate(fs); out,rej=compare(fs,o.ask(fs)); print('##',k)
    if out is None: print(rej); continue
    for d,v,ours,got in out: print('  ',d.mode,'.'.join(d.path),'| model',ours[0] if ours else None,'| F#',sorted(got),v)
