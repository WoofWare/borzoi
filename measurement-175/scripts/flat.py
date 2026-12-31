import json,sys,os,glob,re,shutil
S=sys.argv[1]; F=S+'/fsharp'; OUT=S+'/flat'
paths={'FSharp.Compiler.Service':'src/Compiler','fsc':'src/fsc/fscProject','fsi':'src/fsi/fsiProject','FSharp.Test.Utilities':'tests/FSharp.Test.Utilities','FSharp.Compiler.ComponentTests':'tests/FSharp.Compiler.ComponentTests','FSharp.Compiler.Service.Tests':'tests/FSharp.Compiler.Service.Tests','FSharp.Compiler.Private.Scripting.UnitTests':'tests/FSharp.Compiler.Private.Scripting.UnitTests','FSharpSuite.Tests':'tests/fsharp','FSharp.Compiler.Benchmarks':'tests/benchmarks/FCSBenchmarks/CompilerServiceBenchmarks','FSharp.Build':'src/FSharp.Build','FSharp.DependencyManager.Nuget':'src/FSharp.DependencyManager.Nuget','FSharp.Compiler.Interactive.Settings':'src/FSharp.Compiler.Interactive.Settings'}
keep=set(paths)
esc=lambda s:s.replace('&','&amp;').replace('<','&lt;').replace('"','&quot;')
def write(name,tfm,srcs,defs,lang,pk,refs,exe):
    d=f'{OUT}/{name}'; os.makedirs(d,exist_ok=True)
    x=['<Project Sdk="Microsoft.NET.Sdk">','<PropertyGroup>',f'<TargetFramework>{tfm}</TargetFramework>',f'<OutputType>{"Exe" if exe else "Library"}</OutputType>','<GenerateAssemblyInfo>false</GenerateAssemblyInfo>','<Nullable>disable</Nullable>','<GenerateTargetFrameworkAttribute>false</GenerateTargetFrameworkAttribute>','<DisableImplicitFSharpCoreReference>true</DisableImplicitFSharpCoreReference>']
    if lang: x.append(f'<LangVersion>{lang}</LangVersion>')
    x.append('<DefineConstants>$(DefineConstants);'+';'.join(defs)+'</DefineConstants>')
    x.append('</PropertyGroup><ItemGroup>')
    x+= [f'<Compile Include="{esc(s)}" />' for s in srcs]
    x.append('</ItemGroup><ItemGroup>')
    x+= [f'<PackageReference Include="{k}" Version="{v}" />' for k,v in pk.items()]
    x+= [f'<ProjectReference Include="../{r}/{r}.fsproj" />' for r in refs]
    x.append('</ItemGroup></Project>')
    open(f'{d}/{name}.fsproj','w').write('\n'.join(x)+'\n')
for f in sorted(glob.glob(S+'/args/*.json')):
    n=os.path.basename(f)[:-5]; d=json.load(open(f)); tfm=d['Properties']['TargetFramework']; base=F+'/'+paths[n]
    a=[x['Identity'] for x in d['Items']['FscCommandLineArgs']]
    srcs=[os.path.normpath(os.path.join(base,s.replace('\\','/'))) for s in a if not s.startswith('-')]
    missing=[s for s in srcs if not os.path.exists(s)]
    srcs=[s for s in srcs if s not in missing and not s.endswith('AssemblyAttributes.fs')]
    defs=[]
    for z in a:
        if z.startswith('--define:'):
            z=z[9:]
            if z not in defs and z not in('DEBUG','TRACE','Debug'): defs.append(z)
    lang=next((z[14:] for z in a if z.startswith('--langversion:')),None)
    aj=json.load(open(f'{base}/obj/project.assets.json'))
    fw=aj['project']['frameworks']; key=tfm if tfm in fw else next(iter(fw))
    libs={k.split('/')[0].lower():k.split('/')[1] for k in aj['libraries']}
    pk={k:libs.get(k.lower(),v.get('version','').strip('[]() ,').split(',')[0]) for k,v in fw[key].get('dependencies',{}).items() if v.get('target')=='Package'}
    refs=[]
    for r in aj['project']['restore']['frameworks'][key]['projectReferences']:
        m=os.path.basename(r)[:-7]
        if m in keep: refs.append(m)
    write(n,tfm,srcs,defs,lang,pk,refs,'--target:exe' in a)
    print(n,tfm,len(srcs),'missing',missing[:3],len(missing),'refs',refs,'pk',len(pk))
for n in ['InteractiveService','UntypedTree','FscExe','Tokenizer','EditorService','FsiExe']:
    b=f'{F}/docs/fcs-samples/{n}'; t=open(f'{b}/{n}.fsproj',encoding='utf-8-sig').read()
    srcs=[os.path.normpath(b+'/'+c.replace('\\','/')) for c in re.findall(r'<Compile Include="([^"]+)"',t)]
    print(n,srcs)
    write(n,'net11.0',srcs,[],None,{'FSharp.Core':'11.0.101'},['FSharp.Compiler.Service'],True)
