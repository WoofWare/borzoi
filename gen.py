import itertools,sys
root='./'
def prop(nm,comp,kind,ty,acc,static,obs,self='_'):
    v={'int':'1','string':'"s"'}[ty]
    at=[]
    if comp: at.append(f'CompiledName("{comp}")')
    if obs: at.append('System.Obsolete("OLD")')
    a=f"    [<{'; '.join(at)}>]\n" if at else ''
    st='static member ' if static else 'member '
    q='' if static else '_.'
    acc=acc+' ' if acc else ''
    g=f"get () : {ty} = {v}"; s=f"set (_: {ty}) = ()"
    body={'g':f"with {g}",'s':f"with {s}",'gs':f"with {g}\n        and {s}"}[kind]
    return f"{a}    {st}{acc}{q}{nm}\n        {body}\n"
def sig(nm,comp,kind,ty,static):
    a=f'    [<CompiledName("{comp}")>]\n' if comp else ''
    k={'g':'with get','s':'with set','gs':'with get, set'}[kind]
    return f"{a}    {'static ' if static else ''}member {nm}: {ty} {k}\n"
def gen(owners,sigmode,out,name):
    new=['namespace New\n']; old=['namespace Old\n']; use=[]; fsi=['namespace New\n']
    i=0
    for owner,ok,pk,acc,order,ot,pren,static in itertools.product(owners,['g','s','gs'],['g','s','gs'],['','private','internal'],['O','P'],['int','string'],[False,True],[True,False]):
        if sigmode and (acc!='private' or pren): continue
        i+=1; T=f"T{i}"
        o=prop('O','S',ok,ot,'' if sigmode else acc,static,True)
        pn='P' if pren else 'S'
        p=prop(pn,'S' if pren else None,pk,'string',"",static,False)
        body=o+p if order=='O' else p+o
        other='    member _.Q = \'q\'\n'
        if owner=='class':
            base='' if static else f'    inherit Old.B()\n'; sbase=base.replace('()','')
            new.append(f"type {T}() =\n{base}{body}{other}")
            fsi.append(f"type {T} =\n    new: unit -> {T}\n{sbase}{sig(pn,'S' if pren else None,pk,'string',static)}    member Q: char\n")
        elif owner=='measure': new.append(f"type {T}<[<Measure>] 'u>() =\n{body}{other}")
        elif owner=='struct': new.append(f"[<Struct>]\ntype {T} =\n    val X: int\n{body}{other}")
        elif owner=='record': new.append(f"type {T} =\n    {{ F: int }}\n{body}{other}")
        elif owner=='union': new.append(f"type {T} =\n    | A\n    | B\n{body}{other}")
        old.append(f"type {T}{'<[<Measure>] \'u>' if owner=='measure' else ''}() =\n"+''.join(f"    static member {n} = 4uy\n" for n in 'OPSQ'))
        use.append(f"{T} {owner} {'static' if static else 'inst'} {i}")
    old.append("type B() =\n"+''.join(f"    member _.{n} = 4uy\n" for n in 'OPS'))
    open(root+out+'/Library.fs','w').write('\n'.join(old)+'\n'+'\n'.join(new)) if not sigmode else (open(root+out+'/Old.fs','w').write('\n'.join(old)),open(root+out+'/Library.fs','w').write('\n'.join(new)),open(root+out+'/Library.fsi','w').write('\n'.join(fsi)))
    files='<Compile Include="Library.fs" />' if not sigmode else '<Compile Include="Old.fs" /><Compile Include="Library.fsi" /><Compile Include="Library.fs" />'
    open(root+out+f'/{name}.fsproj','w').write(f'''<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net10.0</TargetFramework><Deterministic>true</Deterministic><NoWarn>$(NoWarn);44;1182</NoWarn><AssemblyName>{name}</AssemblyName><ProduceReferenceAssembly>true</ProduceReferenceAssembly><SatelliteResourceLanguages>en</SatelliteResourceLanguages></PropertyGroup><ItemGroup>{files}</ItemGroup></Project>''')
    open(root+out+'/uses.txt','w').write('\n'.join(use))
    print(i)
gen(['class','measure','struct','record','union'],False,'grid','Grid')
gen(['class'],True,'gridsig','GridSig')
