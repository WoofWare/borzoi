import json,sys,matrix as m
from matrix import *
C={'postbuild_fails2':(lib('<PropertyGroup><PostBuildEvent>test ! -e ../../../fail</PostBuildEvent></PropertyGroup>'),ed('Lib/fail','')),
'prebuild_fails':(lib('<PropertyGroup><PreBuildEvent>test ! -e ../../../fail</PreBuildEvent></PropertyGroup>'),ed('Lib/fail','')),
'drop_ref2':(both(sub('Lib/A.cs',' : Leaf.L',''),app('<Target Name="Drop" AfterTargets="ResolveReferences"><ItemGroup><ReferencePath Remove="@(ReferencePath)" Condition="\'%(Filename)\'==\'Leaf\'"/></ItemGroup></Target>')),None),
'drop_ref_late':(both(sub('Lib/A.cs',' : Leaf.L',''),app('<Target Name="Drop" BeforeTargets="CoreCompile"><ItemGroup><ReferencePathWithRefAssemblies Remove="@(ReferencePathWithRefAssemblies)" Condition="\'%(Filename)\'==\'Leaf\'"/></ItemGroup></Target>')),None),
'steer_bdo_release_prebuilt':(both(ed('App/Directory.Build.targets','<Project><PropertyGroup><BuildDependsOn>Steer;$(BuildDependsOn)</BuildDependsOn></PropertyGroup>'+STEER.format(h='')+'</Project>'),),lambda r: sh(['dotnet','build','-nologo','-v:q','Lib/Lib.csproj'],r)),
'steer_corecompile_before':(app(STEER.format(h='BeforeTargets="CoreBuild"')),None),
'weaver_incremental':(both(ed('Lib/other/Woven.txt','namespace Lib; public class AddedByWeaver {}'),lib('<Target Name="Weave" AfterTargets="CoreCompile" Inputs="@(Compile);other/Woven.txt" Outputs="$(IntermediateOutputPath)woven.stamp"><Csc Sources="@(Compile);other/Woven.txt" References="@(ReferencePathWithRefAssemblies)" OutputAssembly="@(IntermediateAssembly)" OutputRefAssembly="$(IntermediateOutputPath)ref/Lib.dll" TargetType="library" ToolExe="$(CscToolExe)" ToolPath="$(CscToolPath)"/><Touch Files="$(IntermediateOutputPath)woven.stamp" AlwaysCreate="true"/></Target>')),None),
}
if __name__=='__main__':
  for n in sys.argv[1:] or C:
    x=run(n,*C[n]); print(x['case'],x['verdict'],x['current'],'real',x['realbuild'],'first',x['firstbuild'],x['why'],x['ours'],x['real'],x['wrote'][:3],flush=True)
