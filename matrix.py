#!/usr/bin/env python3
"""For each case: build; change; ask twice in -question mode; really build; compare what F#'s compiler was
given with what the question said. WRONG = question says current, but the real build fails or gives other bytes/paths."""
import os,shutil,subprocess,sys,hashlib,json,time
from concurrent.futures import ThreadPoolExecutor
D=os.path.dirname(os.path.abspath(__file__)); sys.path.insert(0,D); import q
ENV={**os.environ,'DOTNET_CLI_USE_MSBUILD_SERVER':'0'}
def sh(args,cwd): return subprocess.run(['timeout','-k','10','300',*args],cwd=cwd,env=ENV,capture_output=True,text=True)
def W(p,s,old=False):
    os.makedirs(os.path.dirname(p),exist_ok=True); open(p,'w').write(s)
    if old: os.utime(p,(1.7e9,1.7e9))
def md(p): return hashlib.md5(open(p,'rb').read()).hexdigest() if os.path.exists(p) else None
def build(r,*x): return sh(['dotnet','build','-nologo','-v:q','-nodeReuse:false',*x,'App/App.fsproj'],r)
def compiled(r):
    """what the real build gives fsc: force App's compile, read the /r: list (project DLLs only) with hashes"""
    os.utime(r+'/App/App.fs')
    p=sh(['dotnet','build','-nologo','-nodeReuse:false','-m:1','-t:Build','-p:ProvideCommandLineArgs=true','-getItem:FscCommandLineArgs','App/App.fsproj'],r)
    refs=set()
    if p.returncode==0:
        for i in json.loads(p.stdout)['Items']['FscCommandLineArgs']:
            a=i['Identity']
            if a.startswith('-r:') and '/nix/store' not in a and '.cache/borzoi' not in a: refs.add(a[3:])
    ab=lambda x:x if os.path.isabs(x) else os.path.join(r,'App',x)
    return p.returncode,{os.path.relpath(ab(x),r):md(ab(x)) for x in refs},p
T='BeforeBuild;BuildOnlySettings;PrepareForBuild;PreBuildEvent;ResolveReferences;FindReferenceAssembliesForReferences'
def run(name,setup,change,buildargs=()):
    r=f'{D}/m/{name}'; shutil.rmtree(r,ignore_errors=True)
    shutil.copytree(D+'/base',r,ignore=shutil.ignore_patterns('bin','obj'))
    setup and setup(r)
    b=build(r,*buildargs); 
    change and change(r)
    a1=q.ask(r+'/App/App.fsproj',targets=T); 
    def said():
        return None
    # what the question names, hashed now
    p=sh(['dotnet','msbuild','-nologo','-m:1','-nodeReuse:false','-question','-t:'+T,'-getItem:ReferencePathWithRefAssemblies','App/App.fsproj'],r)
    ours=None
    if p.returncode==0:
        j=json.loads(p.stdout)['Items']['ReferencePathWithRefAssemblies']
        ours={os.path.relpath(i['FullPath'],r):md(i['FullPath']) for i in j if '/nix/store' not in i['FullPath'] and '.cache/borzoi' not in i['FullPath']}
    rc,real,bp=compiled(r)
    # does an incremental build after the questions equal a rebuild?
    rb=build(r,'--no-incremental'); reb={k:md(os.path.join(r,k)) for k in real}
    cur=[a1['rc']==0,p.returncode==0]
    v='agree' if cur[1] and rc==0 and ours==real else 'declines' if not any(cur) else 'WRONG'
    return dict(case=name,firstbuild=b.returncode,verdict=v,current=cur,s=a1['s'],realbuild=rc,incremental_equals_rebuild=(real==reb),wrote=a1['wrote'],why=a1['errs'][:1],ours=ours if v=='WRONG' else None,real=real if v=='WRONG' else None,berr=[l for l in bp.stdout.splitlines() if 'error' in l][:1])
def ed(f,s,old=False): return lambda r: W(r+'/'+f,s,old)
def rm(*fs): return lambda r:[shutil.rmtree(r+'/'+f) if os.path.isdir(r+'/'+f) else os.remove(r+'/'+f) for f in fs]
def sub(f,a,b): 
    def g(r):
        s=open(r+'/'+f).read(); assert a in s; W(r+'/'+f,s.replace(a,b))
    return g
def lib(x): return sub('Lib/Lib.csproj','</Project>',x+'</Project>')
def both(*fs): return lambda r:[f(r) for f in fs]
STEER='<Target Name="Steer" {h}><ItemGroup><ProjectReference Update="../Lib/Lib.csproj" SetConfiguration="Configuration=Release"/></ItemGroup></Target>'
def app(x): return sub('App/App.fsproj','</Project>',x+'</Project>')
A2='namespace Lib; public class A : Leaf.L { public int F() => 1; public int New() => 2; }'
GEN=both(ed('Gen/Gen.csproj','<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>netstandard2.0</TargetFramework><LangVersion>latest</LangVersion><EnforceExtendedAnalyzerRules>false</EnforceExtendedAnalyzerRules></PropertyGroup><ItemGroup><Reference Include="Microsoft.CodeAnalysis"><HintPath>$(RoslynTargetsPath)/bincore/Microsoft.CodeAnalysis.dll</HintPath></Reference></ItemGroup></Project>'))
def git(r):
    for c in (['init','-q'],['add','-A'],['-c','user.name=x','-c','user.email=x@x','-c','commit.gpgsign=false','commit','-qm','a']): subprocess.run(['git',*c],cwd=r,check=True,capture_output=True)
def commit(r): subprocess.run(['git','-c','user.name=x','-c','user.email=x@x','-c','commit.gpgsign=false','commit','-q','--allow-empty','-m','b'],cwd=r,check=True,capture_output=True)
FL='<PropertyGroup><Flavor Condition="\'$(Flavor)\'==\'\'">P</Flavor></PropertyGroup><ItemGroup><Using Include="Ns$(Flavor)"/></ItemGroup>'
FLS=both(lib(FL),ed('Lib/P.cs','namespace NsP { public class B {} } namespace NsQ { public class B {} }'),ed('Lib/C.cs','namespace Lib; public class C : B {}'))
C={
'none':(None,None),
'app_edit':(None,ed('App/App.fs','module App\nlet z = 3\n')),
'lib_edit':(None,ed('Lib/A.cs',A2)),
'leaf_edit':(None,ed('Leaf/L.cs','namespace Leaf; public class L { public int X => 1; public int Y => 1; }')),
'lib_edit_old_time':(None,ed('Lib/A.cs',A2,True)),
'lib_touch':(None,lambda r:os.utime(r+'/Lib/A.cs')),
'add_file':(None,ed('Lib/N.cs','namespace Lib; public class N {}')),
'add_file_old':(None,ed('Lib/N.cs','namespace Lib; public class N {}',True)),
'remove_file':(None,rm('Lib/E.cs')),
'csproj_define':(both(ed('Lib/D.cs','namespace Lib;\n#if ZED\npublic class Zed {}\n#endif\n')),lib('<PropertyGroup><DefineConstants>$(DefineConstants);ZED</DefineConstants></PropertyGroup>')),
'new_props_old':(both(ed('Lib/D.cs','namespace Lib;\n#if ZED\npublic class Zed {}\n#endif\n')),ed('Lib/Directory.Build.props','<Project><PropertyGroup><DefineConstants>$(DefineConstants);ZED</DefineConstants></PropertyGroup></Project>',True)),
'new_props_assemblyname_old':(None,ed('Lib/Directory.Build.props','<Project><PropertyGroup><AssemblyName>Other</AssemblyName></PropertyGroup></Project>',True)),
'bin_gone':(None,rm('Lib/bin/Debug/net10.0/Lib.dll')),
'ref_gone':(None,rm('Lib/obj/Debug/net10.0/ref')),
'lib_objbin_gone':(None,rm('Lib/obj','Lib/bin')),
'weaver':(both(ed('Lib/other/Woven.txt','namespace Lib; public class AddedByWeaver {}'),lib('<Target Name="Weave" AfterTargets="CoreCompile"><Csc Sources="@(Compile);other/Woven.txt" References="@(ReferencePathWithRefAssemblies)" OutputAssembly="@(IntermediateAssembly)" OutputRefAssembly="$(IntermediateOutputPath)ref/Lib.dll" TargetType="library" ToolExe="$(CscToolExe)" ToolPath="$(CscToolPath)"/></Target>')),None),
'gen_in_builddependson':(ed('Lib/Directory.Build.targets','<Project><PropertyGroup><BuildDependsOn>GenMy;$(BuildDependsOn)</BuildDependsOn></PropertyGroup><Target Name="GenMy"><WriteLinesToFile File="$(IntermediateOutputPath)Gen.cs" Lines="namespace Lib%3B public class Generated {}" Overwrite="true" WriteOnlyWhenDifferent="true"/><ItemGroup><Compile Include="$(IntermediateOutputPath)Gen.cs"/></ItemGroup></Target></Project>'),None),
'gen_input_changed':(both(ed('Lib/schema.txt','Foo'),ed('Lib/Directory.Build.targets','<Project><Target Name="GenMy" BeforeTargets="BeforeBuild"><ReadLinesFromFile File="schema.txt"><Output TaskParameter="Lines" PropertyName="N"/></ReadLinesFromFile><WriteLinesToFile File="$(IntermediateOutputPath)Gen.cs" Lines="namespace Lib%3B public class $(N) {}" Overwrite="true" WriteOnlyWhenDifferent="true"/><ItemGroup><Compile Include="$(IntermediateOutputPath)Gen.cs"/></ItemGroup></Target></Project>')),ed('Lib/schema.txt','Bar')),
'exec_gen_input_changed':(both(ed('Lib/schema.txt','Foo'),lib('<ItemGroup><Compile Include="obj/Gen.cs"/></ItemGroup><Target Name="GenMy" BeforeTargets="BeforeBuild"><Exec Command="sh gen.sh"/></Target>'),ed('Lib/gen.sh','echo "namespace Lib; public class $(cat schema.txt) {}" > obj/Gen.n; cmp -s obj/Gen.n obj/Gen.cs || cp obj/Gen.n obj/Gen.cs\n')),ed('Lib/schema.txt','Bar')),
'postbuild_fails':(lib('<PropertyGroup><PostBuildEvent>test ! -e fail</PostBuildEvent></PropertyGroup>'),ed('Lib/fail','')),
'rollforward':(lib('<PropertyGroup><OutputType>Exe</OutputType></PropertyGroup><ItemGroup><Compile Include="M.txt"/></ItemGroup>') if False else both(ed('Lib/M.cs','static class M { static void Main() {} }'),lib('<PropertyGroup><OutputType>Exe</OutputType></PropertyGroup>')),lib('<PropertyGroup><RollForward>Sideways</RollForward></PropertyGroup>')),
'program':(both(ed('Lib/M.cs','static class M { static void Main() {} }'),lib('<PropertyGroup><OutputType>Exe</OutputType></PropertyGroup>')),None),
'doc_comma':(lib('<PropertyGroup><DocumentationFile>obj/docs,v1.xml</DocumentationFile><NoWarn>1591</NoWarn></PropertyGroup>'),None),
'percent_names':(both(ed('Lib/X Y.cs','namespace Lib; public class XY {}'),ed('Lib/X%20Y.cs','namespace Lib; public class XpY {}')),None),
'percent_edit':(both(ed('Lib/X Y.cs','namespace Lib; public class XY {}'),ed('Lib/X%20Y.cs','namespace Lib; public class XpY {}')),ed('Lib/X%20Y.cs','namespace Lib; public class XpY { public int Z; }')),
'flavour_other_last':(FLS,lambda r: sh(['dotnet','build','-nologo','-v:q','-p:Flavor=Q','Lib/Lib.csproj'],r)),
'define_other_last':(ed('Lib/D.cs','namespace Lib;\n#if ZED\npublic class Zed {}\n#endif\n'),lambda r: sh(['dotnet','build','-nologo','-v:q','-p:DefineConstants=ZED','Lib/Lib.csproj'],r)),
'only_release_built':(None,rm('Lib/bin','Leaf/bin')),
'steer_beforebuild':(app(STEER.format(h='BeforeTargets="BeforeBuild"')),None),
'steer_builddependson':(ed('App/Directory.Build.targets','<Project><PropertyGroup><BuildDependsOn>Steer;$(BuildDependsOn)</BuildDependsOn></PropertyGroup>'+STEER.format(h='')+'</Project>'),None),
'drop_ref_after_resolve':(app('<Target Name="Drop" AfterTargets="ResolveReferences"><ItemGroup><ReferencePath Remove="@(ReferencePath)" Condition="\'%(Filename)\'==\'Leaf\'"/></ItemGroup></Target>'),None),
'lib_drops_leaf':(both(sub('Lib/A.cs',' : Leaf.L','')),sub('Lib/Lib.csproj','<ProjectReference Include="../Leaf/Leaf.csproj"/>','')),
'lib_drops_leaf_old':(both(sub('Lib/A.cs',' : Leaf.L','')),both(sub('Lib/Lib.csproj','<ProjectReference Include="../Leaf/Leaf.csproj"/>',''),lambda r:os.utime(r+'/Lib/Lib.csproj',(1.7e9,1.7e9)))),
'app_adds_ref':(both(ed('Two/Two.csproj','<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>'),ed('Two/T.cs','public class Two {}'),lambda r: sh(['dotnet','build','-nologo','-v:q','Two/Two.csproj'],r)),app('<ItemGroup><ProjectReference Include="../Two/Two.csproj"/></ItemGroup>')),
'app_drops_ref':(ed('App/App.fs','module App\nlet x = 1\n'),sub('App/App.fsproj','<ProjectReference Include="../Lib/Lib.csproj"/>','')),
'multi_tfm_unused':(None,None),
'multi_tfm':(sub('Lib/Lib.csproj','<TargetFramework>net10.0</TargetFramework>','<TargetFrameworks>netstandard2.0;net10.0</TargetFrameworks><!-- -->'),None),
'editorconfig_added':(None,ed('Lib/.editorconfig','root=true\n[*.cs]\ndotnet_diagnostic.CS0168.severity = error\n',True)),
'git':(git,None),
'git_commit':(git,commit),
'lib_body_error_built':(None,both(ed('Lib/A.cs','namespace Lib; public class A : Leaf.L { public int F() => "x"; }'),lambda r:build(r))),
}
if __name__=='__main__':
    names=sys.argv[1:] or list(C)
    with ThreadPoolExecutor(3) as ex:
        for x in ex.map(lambda n:run(n,*C[n]),names): print(json.dumps(x),flush=True)
