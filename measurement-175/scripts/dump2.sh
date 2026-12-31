source "$S/env.sh"; cd "$S/fsharp"
run() { dotnet msbuild "$2" -nologo -t:CoreCompile -p:NonExistentFile=nope/nope -p:ProvideCommandLineArgs=true -p:SkipCompilerExecution=true -p:BuildProjectReferences=false -p:DesignTimeBuild=true -p:Configuration=Debug $3 -getItem:FscCommandLineArgs -getItem:ProjectReference -getProperty:TargetFramework -getProperty:AssemblyName > "$S/args/$1.json" 2> "$S/args/$1.err"; echo "$1 $? $(wc -c < $S/args/$1.json)"; }
run FSharp.Compiler.Service src/Compiler/FSharp.Compiler.Service.fsproj -p:TargetFramework=net11.0 &
run FSharp.Test.Utilities tests/FSharp.Test.Utilities/FSharp.Test.Utilities.fsproj -p:TargetFramework=net11.0 &
run FSharp.Build src/FSharp.Build/FSharp.Build.fsproj -p:TargetFramework=netstandard2.0 &
run FSharp.DependencyManager.Nuget src/FSharp.DependencyManager.Nuget/FSharp.DependencyManager.Nuget.fsproj -p:TargetFramework=netstandard2.0 &
wait
