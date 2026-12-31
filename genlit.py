import itertools
root='./lits/'
V={'int':'1','string':'"s"','decimal':'1.5M'}
def lit(n,c,t,acc):
    a='Literal'+(f'; CompiledName("{c}")' if c else '')
    return f"    [<{a}>]\n    let {acc}{n}: {t} = {V[t]}\n"
old=['namespace Old\n'];new=['namespace New\n'];use=[];i=0
for shape,acc,order,ot,where in itertools.product(['alone','shareR','val'],['','private ','internal '],[0,1],['int','decimal'],['m','n']):
    i+=1;T=f'T{i}'
    o=lit('O',{'alone':'S','shareR':'S','share':'S','swap':'P','val':'S'}[shape],ot,acc)
    p={'alone':lit('P',None,'string',''),'shareR':lit('P','S','string',''),'share':lit('S',None,'string',''),'swap':lit('P','O','string',''),'val':'    [<CompiledName("Z")>]\n    let P = "s"\n'}[shape]
    b=o+p if order==0 else p+o
    q="    [<Literal>]\n    let Q = 'q'\n"
    new.append(f"module {T} =\n{b}{q}")
    old.append(f"module {T} =\n"+''.join(f"    [<Literal>]\n    let {n} = 4uy\n" for n in 'OPSQ'))
    use.append(f"{T} module static {i}")
open(root+'Library.fs','w').write('\n'.join(old)+'\n'+'\n'.join(new))
open(root+'uses.txt','w').write('\n'.join(use))
s=open(root+'../grid/Grid.fsproj').read().replace('>Grid<','>Lits<');open(root+'Lits.fsproj','w').write(s);print(i)
