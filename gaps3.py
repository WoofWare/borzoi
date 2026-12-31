import json,sys,final3 as final,extra,matrix as m
from matrix import *
def tgt(body): return ed('Lib/Directory.Build.targets','<Project><Target Name="G" BeforeTargets="BeforeBuild">'+body+'<ItemGroup><Compile Include="$(IntermediateOutputPath)gen/*.cs"/></ItemGroup></Target></Project>')
S='namespace Lib; public class %s {}'
G={
'copy_continue_on_error':(both(ed('Lib/schema.txt',S%'Foo'),tgt('<Copy SourceFiles="schema.txt" DestinationFiles="$(IntermediateOutputPath)gen/G.cs" ContinueOnError="true" SkipUnchangedFiles="true"/>')),ed('Lib/schema.txt',S%'Bar')),
'copy_plain':(both(ed('Lib/schema.txt',S%'Foo'),tgt('<Copy SourceFiles="schema.txt" DestinationFiles="$(IntermediateOutputPath)gen/G.cs" SkipUnchangedFiles="true"/>')),ed('Lib/schema.txt',S%'Bar')),
'writelines_warnandcontinue':(both(ed('Lib/schema.txt','Foo'),tgt('<ReadLinesFromFile File="schema.txt"><Output TaskParameter="Lines" PropertyName="N"/></ReadLinesFromFile><WriteLinesToFile File="$(IntermediateOutputPath)gen/G.cs" Lines="namespace Lib%3B public class $(N) {}" Overwrite="true" WriteOnlyWhenDifferent="true" ContinueOnError="WarnAndContinue"/>')),ed('Lib/schema.txt','Bar')),
'delete_only_warns':(both(ed('Lib/on.txt',''),tgt('<WriteLinesToFile Condition="Exists(\'on.txt\')" File="$(IntermediateOutputPath)gen/G.cs" Lines="namespace Lib%3B public class Foo {}" Overwrite="true" WriteOnlyWhenDifferent="true"/><Delete Condition="!Exists(\'on.txt\')" Files="$(IntermediateOutputPath)gen/G.cs"/>')),rm('Lib/on.txt')),
}
for n in G:
    z=final.one((n,G[n])); print(z['case'],z['firstbuild'],z['beforechange'],z['v'],z['why'],z['after_one_build'],'\n   ',z['ours'],'\n   ',z['real'],flush=True)
